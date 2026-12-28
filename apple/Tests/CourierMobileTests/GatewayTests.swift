import CourierMobileCore
import CourierMobileTestKit
import Foundation
import Testing

@testable import CourierMobile
@testable import CourierMobileSimulation

/// The gateway with its real queue, timer and file, and a simulated device and server.
/// One test at a time: on a slow computer, sessions of parallel tests exceed the time limits of the
/// protocol, and the device then waits 60 s before the next one.
@Suite(.serialized) struct GatewayTests {
    private let setup = Setup()
    private var file: Data? { try? Data(contentsOf: setup.file.file) }

    @Test func offByDefault() async throws {
        let gateway = setup.gateway()
        gateway.resume()
        #expect(gateway.limits == defaultLimits() && gateway.status.state == .off)
        #expect(await gateway.deliverStored(within: .seconds(20)))
        gateway.setPosition(.init(latitude: 1, longitude: 2, accuracyM: nil, ageMs: 0))
        #expect(gateway.carriedServers.isEmpty)
        gateway.setLimits { $0.minBatteryPercent = 30 }
        #expect(gateway.limits.minBatteryPercent == 30)
        #expect(setup.central.starts == 0 && setup.transport.requests == 0)
    }

    @Test func endToEnd() async throws {
        let gateway = setup.gateway()
        let updates = Task {
            var states: [CourierGateway.RunState] = []
            for await s in gateway.statusUpdates {
                if states.last != s.state { states.append(s.state) }
                if s.totals.uplinksForwarded > 0 { break }
            }
            return states
        }
        setup.send("one")
        // The first status of the stream is `off`.
        try await Task.sleep(for: .milliseconds(100))
        gateway.setLimits {
            $0.enabled = true
            // The app can use the gateway here.
            $0.cacheKib = gateway.limits.cacheKib
        }
        try await wait("no response") { setup.hasResponse(to: "one") }
        #expect(setup.server.received() == [Data("one".utf8)])
        let states = await updates.value
        #expect(states.first == .off && states.last == .running)

        gateway.setLimits { $0.enabled = false }
        #expect(gateway.status.state == .off && !gateway.status.scanning)
        #expect(setup.central.starts == 1)
    }

    /// The gateway asks for one position after a pickup, and the server gets it once.
    @Test func positionAfterAPickup() async throws {
        let gateway = setup.gateway()
        let answers = Task {
            var requests = 0
            for await _ in gateway.positionRequests {
                requests += 1
                gateway.setPosition(
                    .init(latitude: 48.137154, longitude: 11.576124, accuracyM: 12, ageMs: 0))
                break
            }
            return requests
        }
        // The stream exists before the first request.
        try await Task.sleep(for: .milliseconds(100))
        gateway.setLimits {
            $0.enabled = true
            $0.location = .exact
        }
        setup.send("with a place")
        try await wait("no response") { setup.hasResponse(to: "with a place") }
        #expect(await answers.value == 1)
        try await wait("no server") { gateway.carriedServers == [serverName] }
        gateway.erase()
        #expect(gateway.carriedServers.isEmpty && gateway.limits.location == .exact)
    }

    /// Mobile data is off: the uplink waits in the file. A new process sends it in a background
    /// task of the app.
    @Test func restart() async throws {
        setup.phone.change(Readings(network: .metered))
        var gateway: CourierGateway? = setup.gateway()
        gateway?.setLimits { $0.enabled = true }
        setup.send("stored")
        try await wait("no uplink") { gateway?.status.storedUplinks == 1 }
        #expect(setup.transport.requests == 0)
        #expect(await gateway?.deliverStored(within: .milliseconds(300)) == false)
        // The file has the message since its ACK. The process ends without a further save.
        gateway = nil
        try await wait("the gateway did not stop") { setup.central.stops == 1 }

        // The sensors report late.
        let phone = FakePhone(nil)
        let next = setup.gateway(phone: phone, central: SimCentral(setup.device))
        next.resume()
        #expect(next.limits.enabled && next.status.storedUplinks == 1)
        async let done = next.deliverStored(within: .seconds(25))
        try await Task.sleep(for: .milliseconds(200))
        phone.change(Readings(network: .unmetered, app: .background))
        #expect(await done)
        // The first uplink of a new device is a message of the handshake.
        #expect(next.status.storedUplinks == 0 && next.status.totals.uplinksForwarded == 1)
    }

    /// CoreBluetooth ends no attempt on its own. The timer of the gateway does.
    @Test func attemptWithoutResult() async throws {
        let central = SimCentral(setup.device, isSilent: true)
        let gateway = setup.gateway(central: central)
        gateway.setLimits { $0.enabled = true }
        setup.send("silent")
        try await wait("the attempt did not end") { central.cancels == 1 }
        #expect(gateway.status.totals.sessions == 0)
    }

    @Test func deliveryEnds() async throws {
        let gateway = setup.gateway(phone: FakePhone(nil))
        gateway.setLimits { $0.enabled = true }
        let start = ContinuousClock.now
        _ = await gateway.deliverStored(within: .milliseconds(200))
        #expect(ContinuousClock.now - start >= .milliseconds(190))
        let task = Task { await gateway.deliverStored(within: .seconds(3000)) }
        try await Task.sleep(for: .milliseconds(100))
        task.cancel()
        _ = await task.value
        // Cancelled before the delivery began.
        let early = Task {
            try? await Task.sleep(for: .seconds(100))
            return await gateway.deliverStored(within: .seconds(3000))
        }
        early.cancel()
        _ = await early.value
        #expect(ContinuousClock.now - start < .seconds(20))
    }

    @Test func erase() async throws {
        setup.phone.change(Readings(network: .offline))
        let gateway = setup.gateway()
        gateway.setLimits { $0.enabled = true }
        setup.send("erased")
        try await wait("no uplink") { gateway.status.storedUplinks == 1 }
        gateway.erase()
        #expect(gateway.status.storedUplinks == 0 && gateway.limits.enabled)
        let saved = GatewayCore(
            options: Options(platform: .ios, discovery: .profileL, allowPrivateAddresses: false),
            saved: file, now: .now)
        #expect(saved.limits().enabled && saved.status(now: .now).storedUplinks == 0)
    }

    /// The core gets the run time, and the system gets it back when the work ended.
    @Test func runTimeInTheBackground() async throws {
        let gateway = setup.gateway()
        gateway.setLimits { $0.enabled = true }
        try await wait("not running") { gateway.status.scanning }
        #expect(setup.phone.begun == 0)
        setup.phone.change(runTime: 20_000, Readings(network: .unmetered, app: .background))
        try await wait("no end") { setup.phone.ended >= 1 }
        #expect(setup.phone.begun >= 1)
        #expect(gateway.status.pause == .background && !gateway.status.scanning)
        setup.phone.change(Readings(network: .unmetered))
        try await wait("not running again") { gateway.status.scanning }
        #expect(setup.phone.begun == setup.phone.ended)
    }

    /// With the permission of the user the gateway also scans in the background.
    @Test func scanInTheBackground() async throws {
        let gateway = setup.gateway()
        gateway.setLimits {
            $0.enabled = true
            $0.background = true
        }
        try await wait("not running") { gateway.status.scanning }
        setup.phone.change(runTime: 20_000, Readings(network: .unmetered, app: .background))
        try await wait("no end") { setup.phone.ended >= 1 }
        #expect(gateway.status.pause == nil && gateway.status.scanning)
    }

    /// The first run time in the background is over, and the system names no limit for the next one.
    /// The old end must not stop the connections.
    @Test func runTimeWithoutALimitAfterAnOldOne() async throws {
        let gateway = setup.gateway()
        gateway.setLimits {
            $0.enabled = true
            $0.background = true
        }
        try await wait("not running") { gateway.status.scanning }
        setup.phone.change(runTime: 500, Readings(network: .unmetered, app: .background))
        try await wait("no end") { setup.phone.ended >= 1 }
        try await Task.sleep(for: .milliseconds(600))
        setup.phone.changeRunTime(nil)
        setup.send("later")
        try await wait("no response", seconds: 55) { setup.hasResponse(to: "later") }
    }

    /// The first connection fails, and the core permits the next one only after a pause. The system
    /// reports the device once for each scan, so the gateway must scan again after the pause.
    @Test func searchAfterADiscoveryWithoutAConnection() async throws {
        let central = SimCentral(setup.device, failures: 1)
        let gateway = setup.gateway(central: central)
        gateway.setLimits {
            $0.enabled = true
            $0.background = true
        }
        try await wait("not running") { gateway.status.scanning }
        setup.phone.change(runTime: 25_000, Readings(network: .unmetered, app: .background))
        try await wait("no end") { setup.phone.ended >= 1 }
        setup.send("again")
        try await wait("no response", seconds: 55) { setup.hasResponse(to: "again") }
        // The gateway gives the run time back when nothing waits any more.
        try await wait("no end after it", seconds: 55) { setup.phone.begun == setup.phone.ended }
    }

    /// The core stops after an error in `status`. The gateway fetches the actions for it at once.
    @Test func errorInTheStatus() async throws {
        let core = FaultyCore()
        let gateway = CourierGateway(
            configuration: .init(), file: setup.file, central: setup.central,
            transport: setup.transport, phone: setup.phone, makeCore: { _, _, _ in core })
        #expect(gateway.status.state == .fault)
        try await wait("no call that returns a step") { core.ticks == 1 }
        #expect(gateway.status.state == .fault && core.ticks == 1)
    }

    @Test func fileThatIsNotReadableYet() async throws {
        setup.gateway().setLimits { $0.enabled = true }
        let path = setup.file.file.path
        let content = file
        try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: path)
        let gateway = setup.gateway()
        gateway.resume()
        gateway.erase()
        #expect(!gateway.limits.enabled)
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: path)
        #expect(file == content)
        // The gateway tries again without a call of the app.
        try await wait("not loaded") { gateway.limits.enabled }
        try await wait("not started") { gateway.status.scanning }
    }

    /// The file is not readable. A change of the user must not replace it, and it applies later.
    @Test func changeBeforeTheFileIsReadable() async throws {
        setup.phone.change(Readings(network: .offline))
        var first: CourierGateway? = setup.gateway()
        first?.setLimits {
            $0.enabled = true
            $0.minBatteryPercent = 33
        }
        setup.send("kept")
        try await wait("no uplink") { first?.status.storedUplinks == 1 }
        first = nil
        try await wait("the gateway did not stop") { setup.central.stops == 1 }

        let path = setup.file.file.path
        let content = file
        try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: path)
        let gateway = setup.gateway(central: SimCentral(setup.device))
        gateway.setLimits { $0.sessionsPerHour = 7 }
        gateway.setLimits { $0.sessionsPerHour += 1 }
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: path)
        #expect(file == content)
        try await wait("the change did not apply") { gateway.limits.sessionsPerHour == 8 }
        #expect(gateway.limits.enabled && gateway.limits.minBatteryPercent == 33)
        #expect(gateway.status.storedUplinks == 1)
        // The app did not call `resume`.
        try await wait("not started") { gateway.status.state != .off }
    }

    /// The app deletes the data while the file is not readable.
    @Test func eraseBeforeTheFileIsReadable() async throws {
        setup.gateway().setLimits { $0.enabled = true }
        let path = setup.file.file.path
        try FileManager.default.setAttributes([.posixPermissions: 0], ofItemAtPath: path)
        let gateway = setup.gateway(central: SimCentral(setup.device))
        let since = Timestamp.now.unixS
        try await Task.sleep(for: .milliseconds(1100))
        gateway.erase()
        try FileManager.default.setAttributes([.posixPermissions: 0o600], ofItemAtPath: path)
        try await wait("not loaded") { gateway.limits.enabled }
        #expect(gateway.status.totals.sinceUnixS > since)
    }

    /// The system ends the background task of the app. The gateway saves and starts nothing more.
    @Test func cancelledDelivery() async throws {
        let phone = FakePhone(Readings(network: .unmetered, app: .background))
        let gateway = setup.gateway(phone: phone, central: SimCentral(setup.device))
        gateway.setLimits { $0.enabled = true }
        let long = Task { await gateway.deliverStored(within: .seconds(3000)) }
        // Without devices the work ends at once.
        #expect(await long.value)
        setup.phone.change(Readings(network: .offline))
        let silent = setup.gateway(central: SimCentral(setup.device), transport: SilentTransport())
        silent.setLimits { $0.enabled = true }
        setup.send("cancelled")
        try await wait("no uplink") { silent.status.storedUplinks == 1 }
        setup.phone.change(Readings(network: .unmetered, app: .background))
        let short = Task { await silent.deliverStored(within: .seconds(1000)) }
        let task = Task { await silent.deliverStored(within: .seconds(3000)) }
        try await Task.sleep(for: .milliseconds(300))
        #expect(silent.status.forwarding)
        // The other delivery continues with its own time.
        task.cancel()
        #expect(await task.value == false)
        #expect(silent.status.forwarding)
        short.cancel()
        #expect(await short.value == false)
        #expect(!silent.status.forwarding)
        let saved = GatewayCore(
            options: Options(platform: .ios, discovery: .profileL, allowPrivateAddresses: false),
            saved: file, now: .now)
        #expect(saved.status(now: .now).storedUplinks == 1)
    }

    private func protect(_ mode: Int) {
        try? FileManager.default.setAttributes(
            [.posixPermissions: mode], ofItemAtPath: setup.file.directory.path)
    }

    /// A device must not get an ACK if the phone could not store its message. The app is open.
    @Test func noFrameAfterAFailedSave() async throws {
        let central = setup.central
        let cores = Cores { core in
            SavingCore(core) {
                protect(0o500)
                return central.writes
            }
        }
        let gateway = CourierGateway(
            configuration: .init(), file: setup.file, central: setup.central,
            transport: setup.transport, phone: setup.phone, makeCore: cores.make)
        gateway.setLimits { $0.enabled = true }
        setup.send("not stored")
        try await wait("no pause") { gateway.status.pause == .storage }
        #expect(cores.last?.eventsAfterTheSave.first == .saveFailed)
        let writes = cores.last?.writesBefore
        #expect(central.writes == writes && gateway.status.openSessions == 0)
        protect(0o700)
        // The gateway tries again after 10 s. The device waits before it connects again.
        try await wait("not running again") { gateway.status.state == .running }
        #expect(central.writes == writes)
    }

    /// The storage is full, the network is metered, and the app starts again and again. A request
    /// would not be in the count of the day.
    @Test func noMobileDataWithoutTheCount() async throws {
        setup.phone.change(Readings(network: .offline))
        var first: CourierGateway? = setup.gateway()
        first?.setLimits {
            $0.enabled = true
            $0.metered = true
        }
        setup.send("one")
        try await wait("no uplink") { first?.status.storedUplinks == 1 }
        first = nil
        try await wait("the gateway did not stop") { setup.central.stops == 1 }
        protect(0o500)
        let transport = GreedyTransport(setup.server)
        for _ in 0..<3 {
            let central = SimCentral(setup.device)
            var gateway: CourierGateway? = setup.gateway(
                phone: FakePhone(Readings(network: .metered)), central: central,
                transport: transport)
            #expect(gateway?.status.storedUplinks == 1)
            gateway?.resume()
            try await wait("no pause") { gateway?.status.pause == .storage }
            #expect(gateway?.status.forwarding == false)
            gateway = nil
            try await wait("the gateway did not stop") { central.stops == 1 }
        }
        #expect(transport.requests == 0)
        protect(0o700)
        let gateway = setup.gateway(
            phone: FakePhone(Readings(network: .metered)), central: SimCentral(setup.device),
            transport: transport)
        gateway.resume()
        try await wait("no request") { transport.requests >= 1 }
    }

    @Test func fileProperties() throws {
        let store = setup.file
        #expect(try store.read() == nil)
        try store.write(Data([1]))
        try store.write(Data([1, 2]))
        #expect(try store.read() == Data([1, 2]))
        let values = try store.directory.resourceValues(forKeys: [.isExcludedFromBackupKey])
        #expect(values.isExcludedFromBackup == true)
        #expect(
            try FileManager.default.contentsOfDirectory(atPath: store.directory.path) == ["state"])
        // The simulator has no data protection and reports no class. Then this checks nothing.
        let attributes = try FileManager.default.attributesOfItem(atPath: store.file.path)
        if let protection = attributes[.protectionKey] as? FileProtectionType {
            #expect(protection == .completeUntilFirstUserAuthentication)
        }
        try store.write(Data())
        try store.write(Data())
        #expect(try store.read() == nil)
    }

    /// Calls of the app from many threads while messages pass. A call into the core from a second
    /// queue would stop the test.
    @Test func callsFromManyThreads() async throws {
        let gateway = setup.gateway()
        gateway.setLimits { $0.enabled = true }
        setup.send("busy")
        await withTaskGroup(of: Void.self) { group in
            for i in 0..<8 {
                group.addTask {
                    for n in 0..<100 {
                        gateway.setLimits { $0.sessionsPerHour = UInt16(100 + i + n) }
                        _ = gateway.status
                        gateway.setPosition(nil)
                        gateway.resume()
                        await Task.yield()
                    }
                }
            }
        }
        try await wait("no response") { setup.hasResponse(to: "busy") }
        #expect(setup.central.starts == 1)
    }
}

/// The sensors of this computer or simulator report once and give no false battery state.
@Test func sensors() async throws {
    let phone = SystemPhone()
    let queue = DispatchQueue(label: "test")
    let (readings, stream) = AsyncStream.makeStream(of: Readings.self)
    phone.start(queue: queue) { stream.yield($0) }
    Task {
        try? await Task.sleep(for: .seconds(20))
        stream.finish()
    }
    var first = readings.makeAsyncIterator()
    let r = try #require(await first.next())
    #expect(r.batteryPercent.map { $0 <= 100 } ?? true)
    queue.sync { phone.stop() }
}

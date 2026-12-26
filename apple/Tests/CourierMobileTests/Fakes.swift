import CourierMobileCore
import CourierMobileTestKit
import Foundation
import Testing

@testable import CourierMobile

let serverName = "iot.example.com"

/// Waits for a condition of another thread.
func wait(
    _ what: Comment, seconds: Double = 30, location: SourceLocation = #_sourceLocation,
    until condition: () -> Bool
) async throws {
    let end = ContinuousClock.now + .seconds(seconds)
    while !condition() {
        try #require(ContinuousClock.now < end, what, sourceLocation: location)
        try await Task.sleep(for: .milliseconds(5))
    }
}

final class FakePhone: Phone, @unchecked Sendable {
    private let lock = NSLock()
    private var readings: Readings?
    private var report: (() -> Void)?
    private var _runTime: UInt32?
    private var _begun = 0
    private var _ended = 0

    init(_ readings: Readings? = Readings(network: .unmetered)) { self.readings = readings }

    var begun: Int { lock.withLock { _begun } }
    var ended: Int { lock.withLock { _ended } }

    /// `runTime`: the answer to `beginWork`.
    func change(runTime: UInt32? = nil, _ readings: Readings) {
        lock.withLock {
            self.readings = readings
            _runTime = runTime
            return report
        }?()
    }

    func start(queue: DispatchQueue, report: @escaping @Sendable (Readings) -> Void) {
        let now = { @Sendable [self] in
            queue.async { [self] in
                if let r = lock.withLock({ readings }) { report(r) }
            }
        }
        lock.withLock { self.report = now }
        now()
    }
    func stop() {}
    func beginWork() -> UInt32? {
        lock.withLock {
            _begun += 1
            return _runTime
        }
    }
    func endWork() { lock.withLock { _ended += 1 } }
}

/// The server of the test kit without a network.
final class SimTransport: Transport, @unchecked Sendable {
    let server: SimServer
    private let lock = NSLock()
    private var _requests = 0
    var requests: Int { lock.withLock { _requests } }

    init(_ server: SimServer) { self.server = server }

    func exchange(_ request: HttpRequest, metered: Bool) async -> (HttpResult, received: UInt64) {
        lock.withLock { _requests += 1 }
        return (server.exchange(nowMs: Timestamp.now.monoMs, request: request), 4000)
    }
}

/// The device of the test kit as the Bluetooth of the phone. It checks that the gateway uses it on
/// its queue only.
final class SimCentral: Central, @unchecked Sendable {
    let device: SimDevice
    private weak var radio: Radio?
    private var queue: DispatchQueue?
    private var timer: (any DispatchSourceTimer)?
    private var isScanning = false
    private var connected: SimPeripheral?
    private let lock = NSLock()
    private var _starts = 0
    private var _stops = 0
    private var _cancels = 0
    private var _writes = 0
    /// Connection attempts have no result.
    let isSilent: Bool
    var cancels: Int { lock.withLock { _cancels } }
    var writes: Int { lock.withLock { _writes } }
    var starts: Int { lock.withLock { _starts } }
    var stops: Int { lock.withLock { _stops } }

    init(_ device: SimDevice, isSilent: Bool = false) {
        self.device = device
        self.isSilent = isSilent
    }

    fileprivate var now: UInt64 {
        dispatchPrecondition(condition: .onQueue(queue!))
        return Timestamp.now.monoMs
    }

    func start(radio: Radio, queue: DispatchQueue) {
        self.radio = radio
        self.queue = queue
        lock.withLock { _starts += 1 }
        let timer = DispatchSource.makeTimerSource(queue: queue)
        timer.setEventHandler { [weak self] in self?.turn() }
        timer.schedule(deadline: .now(), repeating: .milliseconds(10))
        timer.activate()
        self.timer = timer
        nonisolated(unsafe) let radio = radio
        queue.async { radio.stateChanged(.ready) }
    }
    func stop() {
        if let queue { dispatchPrecondition(condition: .onQueue(queue)) }
        timer?.cancel()
        lock.withLock { _stops += 1 }
    }

    private func turn() {
        let out = device.tick(nowMs: now)
        if let connected {
            deliver(out, to: connected)
        } else if isScanning, let a = device.advertisement() {
            radio?.discovered(
                SimPeripheral(a.peer, self), advertisement: dictionary(a), rssi: -60)
        }
    }

    func scan(serviceUuids: [String], duplicates: Bool) {
        _ = now
        isScanning = true
    }
    func stopScan() {
        _ = now
        isScanning = false
    }
    func connect(_ peripheral: any Peripheral) {
        connected = peripheral as? SimPeripheral
        if !isSilent { radio?.connected(peripheral.peer) }
    }
    func cancel(_ peripheral: any Peripheral) {
        device.disconnected(nowMs: now)
        lock.withLock { _cancels += 1 }
        connected = nil
    }

    fileprivate func countWrite() { lock.withLock { _writes += 1 } }

    fileprivate func deliver(_ out: DeviceOutput, to p: SimPeripheral) {
        for frame in out.frames { radio?.received(frame, from: p.peer) }
        guard out.disconnect, connected === p else { return }
        connected = nil
        radio?.ended(p.peer)
    }

    fileprivate func subscribe(_ p: SimPeripheral) {
        if let out = device.connect(nowMs: now, peer: p.peer, attMtu: UInt16(p.largestWrite + 3)) {
            radio?.subscribed(p.peer)
            deliver(out, to: p)
        } else {
            connected = nil
            radio?.failed(p.peer)
        }
    }
}

final class SimPeripheral: Peripheral, @unchecked Sendable {
    let peer: String
    private let central: SimCentral
    init(_ peer: String, _ central: SimCentral) {
        self.peer = peer
        self.central = central
    }
    let isDisconnected = true
    let isReadyToWrite = true
    let largestWrite = 182
    func subscribe(service: String, characteristic: String) { central.subscribe(self) }
    func write(_ frame: Data) {
        central.countWrite()
        central.deliver(central.device.write(nowMs: central.now, frame: frame), to: self)
    }
}

/// A device that is registered on a server, and a directory for the state file.
struct Setup {
    let server = SimServer(name: serverName, seed: 1)
    let device: SimDevice
    let phone = FakePhone()
    let central: SimCentral
    let transport: SimTransport
    let file = StateFile(
        directory: FileManager.default.temporaryDirectory
            .appendingPathComponent("courier-tests/\(UUID().uuidString)"))

    init() {
        let now = Timestamp.now.monoMs
        device = SimDevice(seed: 1, nowMs: now)
        pair(device: device, server: server, nowMs: now)
        central = SimCentral(device)
        transport = SimTransport(server)
    }

    func gateway(
        phone: FakePhone? = nil, central: SimCentral? = nil, transport: (any Transport)? = nil
    ) -> CourierGateway {
        CourierGateway(
            configuration: .init(), file: file, central: central ?? self.central,
            transport: transport ?? self.transport, phone: phone ?? self.phone)
    }

    func send(_ text: String) {
        #expect(device.uplink(nowMs: Timestamp.now.monoMs, payload: Data(text.utf8)))
    }

    func hasResponse(to text: String) -> Bool {
        !device.responses(payload: Data(text.utf8)).isEmpty
    }
}

/// A core after an error in `status`.
final class FaultyCore: GatewayCoreProtocol, @unchecked Sendable {
    private let lock = NSLock()
    private var _ticks = 0
    var ticks: Int { lock.withLock { _ticks } }
    private let none = Step(actions: [], wakeAtMonoMs: nil, statusChanged: false, idle: true)

    func erase(now: Timestamp) -> Step { none }
    func handle(now: Timestamp, event: Event) -> Step {
        if event == .tick { lock.withLock { _ticks += 1 } }
        return none
    }
    func limits() -> Limits { defaultLimits() }
    func setLimits(now: Timestamp, limits: Limits) -> Step { none }
    func status(now: Timestamp) -> Status {
        let real = GatewayCore(
            options: Options(platform: .ios, discovery: .profileL, allowPrivateAddresses: false),
            saved: nil, now: now)
        var status = real.status(now: now)
        status.state = .fault
        return status
    }
}

/// Requests have no result for a long time.
struct SilentTransport: Transport {
    func exchange(_ request: HttpRequest, metered: Bool) async -> (HttpResult, received: UInt64) {
        try? await Task.sleep(for: .seconds(100))
        return (.failed, 0)
    }
}

/// The core, with a save before the first frames to a device. The real core does this in the
/// background with a discovery format that this version does not have on iOS.
final class SavingCore: GatewayCoreProtocol, @unchecked Sendable {
    private let core: GatewayCore
    // On the queue of the gateway only.
    private let prepare: () -> Void
    private let lock = NSLock()
    private var _eventsAfterTheSave: [Event] = []
    private var isSaved = false
    var eventsAfterTheSave: [Event] { lock.withLock { _eventsAfterTheSave } }

    init(_ core: GatewayCore, prepare: @escaping () -> Void) {
        self.core = core
        self.prepare = prepare
    }

    func handle(now: Timestamp, event: Event) -> Step {
        lock.withLock { if isSaved { _eventsAfterTheSave.append(event) } }
        var step = core.handle(now: now, event: event)
        let hasWrite = step.actions.contains { if case .write = $0 { true } else { false } }
        if hasWrite, !isSaved {
            prepare()
            lock.withLock { isSaved = true }
            step.actions.insert(.save(state: Data([1])), at: 0)
        }
        return step
    }
    func erase(now: Timestamp) -> Step { core.erase(now: now) }
    func limits() -> Limits { core.limits() }
    func setLimits(now: Timestamp, limits: Limits) -> Step {
        core.setLimits(now: now, limits: limits)
    }
    func status(now: Timestamp) -> Status { core.status(now: now) }
}

/// Keeps the core that the gateway created last.
final class Cores: @unchecked Sendable {
    private let lock = NSLock()
    private let wrap: (GatewayCore) -> SavingCore
    private var _last: SavingCore?
    var last: SavingCore? { lock.withLock { _last } }

    init(_ wrap: @escaping (GatewayCore) -> SavingCore) { self.wrap = wrap }

    @Sendable func make(_ options: Options, _ saved: Data?, _ now: Timestamp)
        -> any GatewayCoreProtocol
    {
        let core = wrap(GatewayCore(options: options, saved: saved, now: now))
        lock.withLock { _last = core }
        return core
    }
}

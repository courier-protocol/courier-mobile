import CourierMobileCore
import Foundation
import os

/// Turns the app into a Courier gateway. Create one object at the start of the app and call
/// `resume()`.
///
/// The gateway is off until the app sets `Limits.enabled`. The object can be used from any thread.
public final class CourierGateway: @unchecked Sendable {
    /// The limits of the user. The gateway is off by default.
    public typealias Limits = CourierMobileCore.Limits
    public typealias LocationUse = CourierMobileCore.LocationUse
    public typealias Status = CourierMobileCore.Status
    public typealias RunState = CourierMobileCore.RunState
    public typealias PauseReason = CourierMobileCore.PauseReason
    public typealias Totals = CourierMobileCore.Totals
    public typealias Position = CourierMobileCore.Position

    /// The choices of the app developer.
    public struct Configuration: Sendable {
        /// Certificates in DER form that the gateway accepts as anchors, in addition to the trust
        /// store of the system.
        public var trustAnchors: [Data] = []
        /// Addresses of servers that the gateway does not look up. For a private deployment or a
        /// test. The address filter applies to them.
        public var addresses: [String: FixedAddress] = [:]
        /// Permits addresses that are not reachable from the Internet. For a private deployment.
        public var allowPrivateAddresses = false

        public init() {}
    }

    public struct FixedAddress: Sendable {
        /// IPv4 or IPv6 addresses. The gateway tries them in this order.
        public var ips: [String]
        public var port: UInt16

        public init(ips: [String], port: UInt16 = 443) {
            self.ips = ips
            self.port = port
        }
    }

    // All variables below are used on `queue` only. This is the reason for `@unchecked Sendable`.
    private let queue = DispatchQueue(label: "io.github.courier.mobile", qos: .utility)
    private let isOnQueue = DispatchSpecificKey<Bool>()
    private let options: Options
    private let file: StateFile
    private let central: any Central
    private let transport: any Transport
    private let phone: any Phone
    private let timer: any DispatchSourceTimer

    /// Creates the core. The tests use another one.
    typealias MakeCore = @Sendable (Options, Data?, Timestamp) -> any GatewayCoreProtocol
    private let makeCore: MakeCore
    private var core: any GatewayCoreProtocol
    /// The core has the content of the file. Before that, the gateway does not write the file.
    private var isLoaded = false
    private var isReadingAgain = false
    /// Calls of the app that wait for the content of the file.
    private var waiting: [(CourierGateway) -> Void] = []
    private var isStarted = false
    private var radio: Radio?
    private var events: [Event] = []
    private var isWorking = false
    private var isIdle = true
    private var isFaultHandled = false

    private var bluetooth = BluetoothState.off
    /// `nil` until the sensors reported.
    private var readings: Readings?
    /// End of the run time in the background on the clock of the core.
    private var runTimeEnd: UInt64?
    /// The phone has a background task for this gateway.
    private var hasRunTime = false
    /// The next scan for a peripheral that the core did not connect to.
    private var nextScan: DispatchWorkItem?
    /// Scans of this kind since the last session.
    private var scansInARow = 0

    private var watchers: [UUID: AsyncStream<Status>.Continuation] = [:]
    private var positionWatchers: [UUID: AsyncStream<Void>.Continuation] = [:]
    private struct Delivery {
        let continuation: CheckedContinuation<Bool, Never>
        /// On the clock of the core.
        let end: UInt64
    }
    private var deliveries: [UUID: Delivery] = [:]
    /// Swift tasks that the app cancelled before their delivery began.
    private var cancelled: Set<UUID> = []

    /// Creates the gateway and reads its file. It starts nothing.
    public convenience init(configuration: Configuration = Configuration()) {
        self.init(
            configuration: configuration, file: .standard, central: SystemCentral(),
            transport: TLSTransport(configuration), phone: SystemPhone())
    }

    init(
        configuration: Configuration, file: StateFile, central: any Central,
        transport: any Transport, phone: any Phone,
        makeCore: @escaping MakeCore = { GatewayCore(options: $0, saved: $1, now: $2) }
    ) {
        options = Options(
            platform: .ios, discovery: .profileL,
            allowPrivateAddresses: configuration.allowPrivateAddresses)
        self.file = file
        self.central = central
        self.transport = transport
        self.phone = phone
        self.makeCore = makeCore
        core = makeCore(options, nil, .now)
        timer = DispatchSource.makeTimerSource(queue: queue)
        queue.setSpecific(key: isOnQueue, value: true)
        timer.setEventHandler { [weak self] in self?.received(.tick) }
        timer.schedule(deadline: .distantFuture)
        timer.activate()
        queue.async { self.load() }
    }

    deinit {
        timer.cancel()
        for watcher in watchers.values { watcher.finish() }
        for watcher in positionWatchers.values { watcher.finish() }
        // The central uses the queue until it stops.
        nonisolated(unsafe) let central = central
        let phone = phone
        queue.async {
            central.stop()
            phone.stop()
        }
    }

    // MARK: Interface

    /// Continues with the stored limits. Call it at every start of the app: the system can start
    /// the app for a Bluetooth event.
    public func resume() {
        queue.async { self.whenLoaded { $0.startIfEnabled() } }
    }

    /// The limits that apply.
    public var limits: Limits { onQueue { core.limits() } }

    /// Changes the limits of the user and stores them. The first change to `enabled` shows the
    /// Bluetooth permission dialog of the system.
    ///
    /// The stored limits are not readable before the first unlock after a restart of the phone. The
    /// gateway then runs `change` later, when it read them. Until then `limits` has the defaults.
    public func setLimits(_ change: @escaping @Sendable (inout Limits) -> Void) {
        onQueue {
            whenLoaded {
                var limits = $0.core.limits()
                change(&limits)
                $0.perform($0.core.setLimits(now: .now, limits: limits))
                $0.startIfEnabled()
            }
        }
    }

    /// Status and counters.
    public var status: Status { onQueue { readStatus() } }

    /// The present status, and each change of it. Every call gives a new stream. A slow reader gets
    /// the newest status only.
    public var statusUpdates: AsyncStream<Status> {
        AsyncStream(bufferingPolicy: .bufferingNewest(1)) { stream in
            let id = UUID()
            stream.onTermination = { [weak self] _ in
                guard let self else { return }
                self.queue.async { self.watchers[id] = nil }
            }
            queue.async {
                self.watchers[id] = stream
                stream.yield(self.readStatus())
            }
        }
    }

    /// One element each time the gateway wants a position. Answer with `setPosition`, also with
    /// `nil`: in the background the gateway waits up to 15 s for the answer before it ends its run
    /// time. Without `Limits.location` the stream has no element.
    public var positionRequests: AsyncStream<Void> {
        AsyncStream(bufferingPolicy: .bufferingNewest(1)) { stream in
            let id = UUID()
            stream.onTermination = { [weak self] _ in
                guard let self else { return }
                self.queue.async { self.positionWatchers[id] = nil }
            }
            queue.async { self.positionWatchers[id] = stream }
        }
    }

    /// The servers that answered a message of this phone in the last 7 days, newest first.
    /// `Limits.exactServers` can hold these names. Do not write them to a log.
    public var carriedServers: [String] { onQueue { core.carriedServers(now: .now) } }

    /// Gives a position of the app to the gateway, or `nil` if no position is available. The
    /// gateway drops it unless the user permits it with `Limits.location`, and it drops a position
    /// that is older than 30 s. `nil` also deletes the positions that wait for a request.
    public func setPosition(_ position: Position?) {
        queue.async { self.received(.position(position: position)) }
    }

    /// Sends the stored messages now, for at most `time` and one hour. Use it in a background task of the app
    /// and cancel the Swift task when the system ends it. Returns true if no message is left.
    public func deliverStored(within time: Duration) async -> Bool {
        let id = UUID()
        return await withTaskCancellationHandler {
            await withCheckedContinuation { continuation in
                queue.async { self.deliver(id, continuation, within: time) }
            }
        } onCancel: {
            queue.async { self.cancelDelivery(id) }
        }
    }

    /// Deletes all stored messages, server names and counters. The limits stay.
    public func erase() {
        onQueue { whenLoaded { $0.perform($0.core.erase(now: .now)) } }
    }

    /// Runs `body` on the queue. `setLimits` calls code of the app, which can use the gateway.
    private func onQueue<T>(_ body: () -> T) -> T {
        DispatchQueue.getSpecific(key: isOnQueue) == true ? body() : queue.sync(execute: body)
    }

    private func readStatus() -> Status {
        let status = core.status(now: .now)
        if status.state == .fault, !isFaultHandled {
            isFaultHandled = true
            // The next step has the actions that stop the scan and the connections.
            queue.async { self.received(.tick) }
        }
        return status
    }

    // MARK: Start

    /// The file is not readable before the first unlock after a restart of the phone. The gateway
    /// then stays off, keeps the file and tries again later.
    private func whenLoaded(_ work: @escaping (CourierGateway) -> Void) {
        load()
        if isLoaded { work(self) } else { waiting.append(work) }
    }

    private func load() {
        guard !isLoaded else { return }
        do {
            let saved = try file.read()
            core = makeCore(options, saved, .now)
            isLoaded = true
        } catch {
            log.error("The state file is not readable")
            guard !isReadingAgain else { return }
            isReadingAgain = true
            queue.asyncAfter(deadline: .now() + 5) { [weak self] in
                self?.isReadingAgain = false
                self?.load()
            }
            return
        }
        let calls = waiting
        waiting = []
        for call in calls { call(self) }
    }

    private func startIfEnabled() {
        guard !isStarted, core.limits().enabled else { return }
        isStarted = true
        let radio = Radio(
            central: central,
            report: { [weak self] in self?.received($0) },
            reportState: { [weak self] in
                self?.bluetooth = $0
                self?.phoneChanged()
            })
        self.radio = radio
        phone.start(queue: queue) { [weak self] readings in
            guard let self else { return }
            self.readings = readings
            if readings.app == .foreground { self.endRunTime() }
            self.phoneChanged()
        }
        central.start(radio: radio, queue: queue)
    }

    // MARK: Events in, actions out

    private func received(_ event: Event) {
        if case .connected = event { scansInARow = 0 }
        askForRunTime()
        events.append(event)
        work()
    }

    private func phoneChanged() {
        askForRunTime()
        appendPhone()
        work()
    }

    private func appendPhone() {
        guard let readings else { return }
        let now = Timestamp.now.monoMs
        let left = runTimeEnd.map { UInt32(clamping: $0 > now ? $0 - now : 0) }
        events.append(
            .phone(
                state: PhoneState(
                    bluetooth: bluetooth, network: readings.network,
                    batteryPercent: readings.batteryPercent, charging: readings.charging,
                    powerSaver: readings.powerSaver, app: readings.app, runTimeLeftMs: left)))
    }

    /// The core handles one event completely before the next one. An action can cause an event at
    /// once, so the events wait in a list.
    private func work() {
        dispatchPrecondition(condition: .onQueue(queue))
        guard !isWorking else { return }
        isWorking = true
        while !events.isEmpty {
            execute(core.handle(now: .now, event: events.removeFirst()))
        }
        isWorking = false
        planNextScan()
        // Before the first report of the sensors the core does not know the network.
        if isIdle, readings != nil {
            for id in Array(deliveries.keys) { endDelivery(id) }
            // A suspended process would not start the scan.
            if nextScan == nil { endRunTime() }
        }
    }

    /// The core can decline a connection for some time, for example after a failure. The system
    /// reports the peripheral once for each scan, so the gateway needs a new scan after that time.
    /// The time grows, and the scan starts before the run time ends: it can wake the process.
    private func planNextScan() {
        guard let radio, radio.hasMissed else {
            nextScan?.cancel()
            nextScan = nil
            return
        }
        guard nextScan == nil else { return }
        var ms = min(6000 << min(scansInARow, 2), 20_000)
        if let runTimeEnd {
            let now = Timestamp.now.monoMs
            let left = Int(clamping: runTimeEnd > now ? runTimeEnd - now : 0)
            ms = min(ms, max(left - 1000, 500))
        }
        scansInARow += 1
        let item = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.nextScan = nil
            self.radio?.scanAgain()
            self.work()
        }
        nextScan = item
        queue.asyncAfter(deadline: .now() + .milliseconds(ms), execute: item)
    }

    /// Executes a step that no event caused.
    private func perform(_ step: Step) {
        isWorking = true
        execute(step)
        isWorking = false
        work()
    }

    private func execute(_ step: Step) {
        // After a failed save the file has neither the message of an ACK, nor the connection and the
        // request that the limits count.
        var isSaved = true
        var notSent: [Event] = []
        for action in step.actions {
            switch action {
            case .scan(let plan):
                radio?.scan(plan)
            case .connect(let peer, let service, let characteristic):
                if isSaved {
                    radio?.connect(peer, service: service, characteristic: characteristic)
                }
            case .write(let peer, let frame):
                if isSaved { radio?.write(frame, to: peer) }
            case .disconnect(let peer):
                radio?.disconnect(peer)
            case .http(let id, let request):
                if isSaved {
                    exchange(id, request)
                } else {
                    notSent.append(.http(id: id, result: .offline, receivedBytes: 0))
                }
            case .save(let state):
                isSaved = save(state)
            case .requestPosition:
                for watcher in positionWatchers.values { watcher.yield() }
            }
        }
        if !isSaved { events.insert(contentsOf: [.saveFailed] + notSent, at: 0) }
        isIdle = step.idle
        let now = Timestamp.now.monoMs
        if let wake = step.wakeAtMonoMs {
            let wait = Int(clamping: wake > now ? wake - now : 0)
            timer.schedule(deadline: .now() + .milliseconds(wait), leeway: .milliseconds(20))
        } else {
            timer.schedule(deadline: .distantFuture)
        }
        if step.statusChanged, !watchers.isEmpty {
            let status = readStatus()
            for watcher in watchers.values { watcher.yield(status) }
        }
    }

    private func exchange(_ id: UInt64, _ request: HttpRequest) {
        // The core counts the bytes only if the network is metered now.
        let metered = core.limits().metered && readings?.network == .metered
        Task(priority: .utility) { [transport, weak self] in
            let (result, received) = await transport.exchange(request, metered: metered)
            guard let self else { return }
            self.queue.async {
                // Without a network a failed connection says nothing about the server.
                let offline = result == .noConnection && self.readings?.network == .offline
                self.received(
                    .http(
                        id: id, result: offline ? .offline : result, receivedBytes: received))
            }
        }
    }

    /// False if the file could not be written.
    private func save(_ state: Data) -> Bool {
        guard isLoaded else { return true }
        do {
            try file.write(state)
            return true
        } catch {
            log.error("The state file is not writable")
            return false
        }
    }

    // MARK: Run time in the background

    /// Each event in the background can be the first one after a suspension. The core then needs
    /// the new run time before the event.
    private func askForRunTime() {
        guard readings?.app == .background,
            runTimeEnd.map({ $0 <= Timestamp.now.monoMs }) ?? !hasRunTime
        else { return }
        // Without a limit of the system the end of an earlier run time must not stay in the core. It
        // would start no connection any more.
        hasRunTime = true
        runTimeEnd = phone.beginWork().map { Timestamp.now.monoMs + UInt64($0) }
        appendPhone()
        events.append(.tick)
    }

    private func endRunTime() {
        guard hasRunTime || runTimeEnd != nil else { return }
        hasRunTime = false
        runTimeEnd = nil
        phone.endWork()
    }

    private func deliver(
        _ id: UUID, _ continuation: CheckedContinuation<Bool, Never>, within time: Duration
    ) {
        let (s, attoseconds) = time.components
        let ms = min(max(s, 0), 3600) * 1000 + max(attoseconds, 0) / 1_000_000_000_000_000
        let end = Timestamp.now.monoMs + UInt64(ms)
        deliveries[id] = Delivery(continuation: continuation, end: end)
        load()
        startIfEnabled()
        guard isStarted, cancelled.remove(id) == nil else { return endDelivery(id) }
        queue.asyncAfter(deadline: .now() + .milliseconds(Int(ms))) { self.endDelivery(id) }
        if readings?.app != .foreground { runTimeEnd = max(end, runTimeEnd ?? 0) }
        phoneChanged()
        received(.tick)
    }

    private func endDelivery(_ id: UUID) {
        if let delivery = deliveries.removeValue(forKey: id) { finish(delivery) }
    }

    private func finish(_ delivery: Delivery) {
        delivery.continuation.resume(returning: isLoaded && readStatus().storedUplinks == 0)
    }

    /// The system ends the background task of the app. The process can stop as soon as the delivery
    /// returns, so the core ends its work and saves before that.
    private func cancelDelivery(_ id: UUID) {
        guard let delivery = deliveries.removeValue(forKey: id) else {
            cancelled.insert(id)
            return
        }
        if readings?.app == .background {
            runTimeEnd = deliveries.values.map(\.end).max() ?? Timestamp.now.monoMs
            appendPhone()
            events.append(.tick)
            work()
        }
        finish(delivery)
    }
}

/// Names no device and no server.
private let log = Logger(subsystem: "io.github.courier.mobile", category: "gateway")

extension Timestamp {
    /// The monotonic clock also counts while the phone sleeps.
    static var now: Timestamp {
        Timestamp(
            monoMs: clock_gettime_nsec_np(CLOCK_MONOTONIC_RAW) / 1_000_000,
            unixS: UInt64(max(0, Date().timeIntervalSince1970)))
    }
}

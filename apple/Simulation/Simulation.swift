import CoreBluetooth
import CourierMobileCore
import CourierMobileTestKit
import Foundation

@testable import CourierMobile

// The phone, the device and the server of the tests. An app can use them for a test of its own: this
// target is part of the product `CourierMobile` only with COURIER_MOBILE_TESTING=1.

let serverName = "iot.example.com"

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

    /// Changes the answer to `beginWork` and reports nothing.
    func changeRunTime(_ runTime: UInt32?) { lock.withLock { _runTime = runTime } }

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

/// The dictionary that CoreBluetooth would give for an advertisement.
func dictionary(_ a: Advertisement) -> [String: Any] {
    let data = a.serviceData.map { (CBUUID(string: $0.uuid), $0.data) }
    return [
        CBAdvertisementDataServiceUUIDsKey: a.serviceUuids.map(CBUUID.init(string:)),
        CBAdvertisementDataServiceDataKey: Dictionary(uniqueKeysWithValues: data),
        CBAdvertisementDataIsConnectable: NSNumber(value: a.connectable),
    ]
}

/// The device of the test kit as the Bluetooth of the phone. It checks that the gateway uses it on
/// its queue only.
final class SimCentral: Central, @unchecked Sendable {
    let device: SimDevice
    private weak var radio: Radio?
    private var queue: DispatchQueue?
    private var timer: (any DispatchSourceTimer)?
    private var isScanning = false
    /// The system reports a peripheral once for each scan without duplicates.
    private var reportsOnce = false
    private var reported: Set<String> = []
    /// The system reports only peripherals with one of these UUIDs. Empty: all peripherals.
    private var filter: [String] = []
    /// This number of connection attempts fails.
    private var failures: Int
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

    init(_ device: SimDevice, isSilent: Bool = false, failures: Int = 0) {
        self.device = device
        self.failures = failures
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
        } else if isScanning, let a = device.advertisement(),
            filter.isEmpty || a.serviceUuids.contains(where: filter.contains),
            reported.insert(a.peer).inserted || !reportsOnce
        {
            radio?.discovered(
                SimPeripheral(a.peer, self), advertisement: dictionary(a), rssi: -60)
        }
    }

    func scan(serviceUuids: [String], duplicates: Bool) {
        _ = now
        isScanning = true
        reportsOnce = !duplicates
        reported = []
        filter = serviceUuids
    }
    func stopScan() {
        _ = now
        isScanning = false
    }
    func connect(_ peripheral: any Peripheral) {
        if failures > 0 {
            failures -= 1
            radio?.ended(peripheral.peer)
            return
        }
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
        let isAccepted = device.uplink(nowMs: Timestamp.now.monoMs, payload: Data(text.utf8))
        precondition(isAccepted, "the device has no place for the message")
    }

    func hasResponse(to text: String) -> Bool {
        !device.responses(payload: Data(text.utf8)).isEmpty
    }
}

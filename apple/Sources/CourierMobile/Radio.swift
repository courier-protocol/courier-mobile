import CoreBluetooth
import CourierMobileCore
import Foundation

/// The part of `CBCentralManager` that the radio uses.
protocol Central: AnyObject {
    /// Creates the manager. The system can show the Bluetooth permission dialog now. The central
    /// calls the methods of `radio` on `queue`.
    func start(radio: Radio, queue: DispatchQueue)
    func stop()
    /// An empty list means every peripheral.
    func scan(serviceUuids: [String], duplicates: Bool)
    func stopScan()
    func connect(_ peripheral: any Peripheral)
    func cancel(_ peripheral: any Peripheral)
}

/// The part of `CBPeripheral` that the radio uses.
protocol Peripheral: AnyObject {
    var peer: String { get }
    /// No connection, no attempt, and no connection that ends.
    var isDisconnected: Bool { get }
    var isReadyToWrite: Bool { get }
    var largestWrite: Int { get }
    /// Finds the service and the characteristic, and enables notifications. The central then calls
    /// `Radio.subscribed` or `Radio.failed`.
    func subscribe(service: String, characteristic: String)
    func write(_ frame: Data)
}

/// Connections, write queues and the filter of discoveries. Not thread-safe: the gateway and the
/// central use it on one queue.
final class Radio {
    private final class Link {
        let peripheral: any Peripheral
        let service: String
        let characteristic: String
        var isOpen = false
        var writes: [Data] = []

        init(_ peripheral: any Peripheral, _ service: String, _ characteristic: String) {
            self.peripheral = peripheral
            self.service = service
            self.characteristic = characteristic
        }
    }

    private let central: any Central
    private let report: (Event) -> Void
    private let reportState: (BluetoothState) -> Void
    private var state = BluetoothState.off
    private var plan: ScanPlan?
    private var links: [String: Link] = [:]
    /// The peripheral of the discovery that the core handles now. The core connects at once or
    /// not at all, so the radio keeps no other peripheral.
    private var candidate: (any Peripheral)?
    /// The system reported a peripheral, and the core did not connect to it. This scan does not
    /// report it again.
    private(set) var hasMissed = false

    init(
        central: any Central, report: @escaping (Event) -> Void,
        reportState: @escaping (BluetoothState) -> Void
    ) {
        self.central = central
        self.report = report
        self.reportState = reportState
    }

    // MARK: Actions of the core

    func scan(_ plan: ScanPlan?) {
        self.plan = plan
        hasMissed = false
        // Without Bluetooth the manager permits no call.
        guard state == .ready else { return }
        if let plan {
            central.scan(serviceUuids: plan.serviceUuids, duplicates: plan.duplicates)
        } else {
            central.stopScan()
        }
    }

    func connect(_ peer: String, service: String, characteristic: String) {
        guard let peripheral = candidate, peripheral.peer == peer, links[peer] == nil,
            // An earlier connection can still end. Its events would be taken for the new one.
            peripheral.isDisconnected
        else { return report(.connectFailed(peer: peer)) }
        links[peer] = Link(peripheral, service, characteristic)
        // The end of this connection starts a new scan.
        hasMissed = false
        central.connect(peripheral)
    }

    /// Without duplicates the system reports a peripheral once for each scan. A new scan reports it
    /// again if it still has a message.
    func scanAgain() {
        hasMissed = false
        if state == .ready, let plan, !plan.duplicates {
            central.scan(serviceUuids: plan.serviceUuids, duplicates: false)
        }
    }

    func write(_ frame: Data, to peer: String) {
        guard let link = links[peer], link.isOpen else { return }
        link.writes.append(frame)
        sendWrites(link)
    }

    func disconnect(_ peer: String) {
        guard let link = links.removeValue(forKey: peer) else { return }
        central.cancel(link.peripheral)
        scanAgain()
    }

    // MARK: Events of the central

    func stateChanged(_ new: BluetoothState) {
        state = new
        if new != .ready {
            // The system ends all connections without an event for each.
            for peer in links.keys.sorted() { ended(peer) }
        }
        reportState(new)
    }

    func discovered(_ peripheral: any Peripheral, advertisement: [String: Any], rssi: Int) {
        guard let plan,
            let event = discovery(
                peer: peripheral.peer, advertisement: advertisement, rssi: rssi, plan: plan)
        else { return }
        candidate = peripheral
        // `connect` clears it. The gateway reads it at the end of `report`.
        if !plan.duplicates { hasMissed = true }
        report(event)
        candidate = nil
    }

    func connected(_ peer: String) {
        guard let link = links[peer] else { return }
        link.peripheral.subscribe(service: link.service, characteristic: link.characteristic)
    }

    func subscribed(_ peer: String) {
        guard let link = links[peer], !link.isOpen else { return }
        link.isOpen = true
        // The ATT header has 3 bytes.
        report(.connected(peer: peer, attMtu: UInt16(clamping: link.peripheral.largestWrite + 3)))
    }

    func received(_ frame: Data, from peer: String) {
        // The first notification can arrive before the confirmation of the subscription.
        subscribed(peer)
        if links[peer] != nil { report(.frame(peer: peer, data: frame)) }
    }

    func readyToWrite(_ peer: String) {
        if let link = links[peer], !link.writes.isEmpty { sendWrites(link) }
    }

    /// The service is missing, or the subscription failed.
    func failed(_ peer: String) {
        guard let link = links[peer] else { return }
        central.cancel(link.peripheral)
        ended(peer)
    }

    /// The connection or the attempt has ended.
    func ended(_ peer: String) {
        guard let link = links.removeValue(forKey: peer) else { return }
        report(link.isOpen ? .disconnected(peer: peer) : .connectFailed(peer: peer))
        scanAgain()
    }

    private func sendWrites(_ link: Link) {
        while !link.writes.isEmpty, link.peripheral.isReadyToWrite {
            link.peripheral.write(link.writes.removeFirst())
        }
        if link.writes.isEmpty { report(.writesDone(peer: link.peripheral.peer)) }
    }
}

/// Translates the dictionary of CoreBluetooth. `nil`: the discovery has no UUID of the plan.
func discovery(peer: String, advertisement: [String: Any], rssi: Int, plan: ScanPlan) -> Event? {
    let lists = [
        CBAdvertisementDataServiceUUIDsKey, CBAdvertisementDataOverflowServiceUUIDsKey,
    ]
    let uuids = lists.flatMap { advertisement[$0] as? [CBUUID] ?? [] }.map(uuidText)
    let data = (advertisement[CBAdvertisementDataServiceDataKey] as? [CBUUID: Data] ?? [:])
        .map { ServiceData(uuid: uuidText($0.key), data: $0.value) }
    guard
        uuids.contains(where: plan.serviceUuids.contains)
            || data.contains(where: { plan.serviceDataUuids.contains($0.uuid) })
    else { return nil }
    return .discovered(
        peer: peer, serviceUuids: uuids, serviceData: data,
        // The system reports 127 if it has no value.
        rssi: rssi == 127 ? nil : Int16(clamping: rssi),
        connectable: (advertisement[CBAdvertisementDataIsConnectable] as? NSNumber)?.boolValue)
}

/// The 128-bit form in lower case. `CBUUID` shortens a UUID that Bluetooth assigned.
func uuidText(_ uuid: CBUUID) -> String {
    let text = uuid.uuidString.lowercased()
    switch text.count {
    case 4: return "0000\(text)-0000-1000-8000-00805f9b34fb"
    case 8: return "\(text)-0000-1000-8000-00805f9b34fb"
    default: return text
    }
}

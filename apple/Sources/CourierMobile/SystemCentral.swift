import CoreBluetooth
import CourierMobileCore
import Foundation

/// CoreBluetooth. No test runs this file, because the simulator has no Bluetooth. It therefore only
/// passes calls and events on. The logic is in `Radio`.
final class SystemCentral: NSObject, Central {
    private weak var radio: Radio?
    private var manager: CBCentralManager?
    /// Peripherals with a connection or an attempt.
    private var active: [UUID: SystemPeripheral] = [:]
    private var restored: [CBPeripheral] = []

    func start(radio: Radio, queue: DispatchQueue) {
        self.radio = radio
        var options: [String: Any] = [CBCentralManagerOptionShowPowerAlertKey: false]
        #if os(iOS)
            // The system permits the identifier only with this background mode.
            let modes = Bundle.main.object(forInfoDictionaryKey: "UIBackgroundModes") as? [String]
            if modes?.contains("bluetooth-central") == true {
                options[CBCentralManagerOptionRestoreIdentifierKey] = "io.github.courier.mobile"
            }
        #endif
        manager = CBCentralManager(delegate: self, queue: queue, options: options)
    }

    func stop() {
        manager?.delegate = nil
        if manager?.state == .poweredOn {
            manager?.stopScan()
            active.values.forEach(cancel)
        }
        manager = nil
    }

    func scan(serviceUuids: [String], duplicates: Bool) {
        manager?.scanForPeripherals(
            withServices: serviceUuids.isEmpty ? nil : serviceUuids.map(CBUUID.init(string:)),
            options: [CBCentralManagerScanOptionAllowDuplicatesKey: duplicates])
    }

    func stopScan() { manager?.stopScan() }

    func connect(_ peripheral: any Peripheral) {
        guard let p = peripheral as? SystemPeripheral else { return }
        active[p.system.identifier] = p
        p.system.delegate = self
        manager?.connect(p.system)
    }

    func cancel(_ peripheral: any Peripheral) {
        guard let p = peripheral as? SystemPeripheral else { return }
        active[p.system.identifier] = nil
        if manager?.state == .poweredOn { manager?.cancelPeripheralConnection(p.system) }
    }
}

extension SystemCentral: CBCentralManagerDelegate {
    func centralManager(_: CBCentralManager, willRestoreState dict: [String: Any]) {
        restored = dict[CBCentralManagerRestoredStatePeripheralsKey] as? [CBPeripheral] ?? []
    }

    func centralManagerDidUpdateState(_ manager: CBCentralManager) {
        if manager.state == .poweredOn {
            // A session cannot continue in a new process. The core starts its own scan.
            restored.forEach(manager.cancelPeripheralConnection)
            restored = []
            manager.stopScan()
        } else {
            active = [:]
        }
        let state: BluetoothState =
            switch manager.state {
            case .poweredOn: .ready
            case .unauthorized: .denied
            case .unsupported: .unsupported
            default: .off
            }
        radio?.stateChanged(state)
    }

    func centralManager(
        _: CBCentralManager, didDiscover peripheral: CBPeripheral,
        advertisementData: [String: Any], rssi: NSNumber
    ) {
        radio?.discovered(
            SystemPeripheral(peripheral), advertisement: advertisementData, rssi: rssi.intValue)
    }

    func centralManager(_: CBCentralManager, didConnect peripheral: CBPeripheral) {
        radio?.connected(peripheral.peer)
    }

    func centralManager(
        _: CBCentralManager, didFailToConnect peripheral: CBPeripheral, error: (any Error)?
    ) { ended(peripheral) }

    func centralManager(
        _: CBCentralManager, didDisconnectPeripheral peripheral: CBPeripheral, error: (any Error)?
    ) { ended(peripheral) }

    private func ended(_ peripheral: CBPeripheral) {
        active[peripheral.identifier] = nil
        radio?.ended(peripheral.peer)
    }
}

extension SystemCentral: CBPeripheralDelegate {
    func peripheral(_ peripheral: CBPeripheral, didDiscoverServices error: (any Error)?) {
        guard let p = active[peripheral.identifier] else { return }
        guard let service = peripheral.services?.first(where: { $0.uuid == p.service }),
            let uuid = p.characteristic
        else { return failed(peripheral) }
        peripheral.discoverCharacteristics([uuid], for: service)
    }

    func peripheral(
        _ peripheral: CBPeripheral, didDiscoverCharacteristicsFor service: CBService,
        error: (any Error)?
    ) {
        guard let p = active[peripheral.identifier] else { return }
        p.found = service.characteristics?.first { $0.uuid == p.characteristic }
        guard let found = p.found else { return failed(peripheral) }
        peripheral.setNotifyValue(true, for: found)
    }

    func peripheral(
        _ peripheral: CBPeripheral, didUpdateNotificationStateFor characteristic: CBCharacteristic,
        error: (any Error)?
    ) {
        guard characteristic.isNotifying else { return failed(peripheral) }
        radio?.subscribed(peripheral.peer)
    }

    func peripheral(
        _ peripheral: CBPeripheral, didUpdateValueFor characteristic: CBCharacteristic,
        error: (any Error)?
    ) {
        guard error == nil, let value = characteristic.value else { return }
        radio?.received(value, from: peripheral.peer)
    }

    func peripheralIsReady(toSendWriteWithoutResponse peripheral: CBPeripheral) {
        radio?.readyToWrite(peripheral.peer)
    }

    func peripheral(_ peripheral: CBPeripheral, didModifyServices invalidated: [CBService]) {
        let service = active[peripheral.identifier]?.service
        if invalidated.contains(where: { $0.uuid == service }) { failed(peripheral) }
    }

    private func failed(_ peripheral: CBPeripheral) { radio?.failed(peripheral.peer) }
}

/// A `CBPeripheral` with the characteristic that the gateway uses.
final class SystemPeripheral: Peripheral {
    fileprivate let system: CBPeripheral
    fileprivate var service: CBUUID?
    fileprivate var characteristic: CBUUID?
    fileprivate var found: CBCharacteristic?

    fileprivate init(_ system: CBPeripheral) { self.system = system }

    var peer: String { system.peer }
    var isDisconnected: Bool { system.state == .disconnected }
    var isReadyToWrite: Bool { system.canSendWriteWithoutResponse }
    var largestWrite: Int { system.maximumWriteValueLength(for: .withoutResponse) }

    func subscribe(service: String, characteristic: String) {
        let uuid = CBUUID(string: service)
        self.service = uuid
        self.characteristic = CBUUID(string: characteristic)
        system.discoverServices([uuid])
    }

    func write(_ frame: Data) {
        if let found { system.writeValue(frame, for: found, type: .withoutResponse) }
    }
}

extension CBPeripheral {
    fileprivate var peer: String { identifier.uuidString.lowercased() }
}

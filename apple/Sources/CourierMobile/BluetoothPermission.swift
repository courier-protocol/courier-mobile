import CoreBluetooth

/// The decision about Bluetooth for this app.
public enum BluetoothPermission: Sendable {
    /// The system asks when the gateway starts for the first time.
    case notAsked
    /// The user can change it in the settings of the phone.
    case refused
    /// The user cannot change it, for example because an organization manages the phone.
    case restricted
    case allowed

    init(_ authorization: CBManagerAuthorization) {
        switch authorization {
        case .notDetermined: self = .notAsked
        case .restricted: self = .restricted
        case .allowedAlways: self = .allowed
        default: self = .refused
        }
    }
}

extension CourierGateway {
    /// Reads the permission. It shows no dialog and does not start Bluetooth.
    public static var bluetoothPermission: BluetoothPermission { .init(CBManager.authorization) }
}

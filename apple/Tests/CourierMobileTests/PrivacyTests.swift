import CoreBluetooth
import Foundation
import Testing

@testable import CourierMobile

@Suite struct PrivacyTests {
    @Test func bluetoothPermission() {
        #expect(BluetoothPermission(.notDetermined) == .notAsked)
        #expect(BluetoothPermission(.denied) == .refused)
        #expect(BluetoothPermission(.restricted) == .restricted)
        #expect(BluetoothPermission(.allowedAlways) == .allowed)
    }

    /// The reports of Xcode contain the manifest if the bundle of the package has it.
    @Test func privacyManifest() throws {
        let url = Bundle.module.url(forResource: "PrivacyInfo", withExtension: "xcprivacy")
        let manifest = try PropertyListSerialization.propertyList(
            from: Data(contentsOf: #require(url)), format: nil)
        let content = try #require(manifest as? [String: Any])
        #expect(content["NSPrivacyTracking"] as? Bool == false)
        #expect((content["NSPrivacyTrackingDomains"] as? [Any])?.isEmpty == true)
        #expect((content["NSPrivacyCollectedDataTypes"] as? [Any])?.isEmpty == true)
        let apis = try #require(content["NSPrivacyAccessedAPITypes"] as? [[String: Any]])
        #expect(apis.count == 1)
        let type = apis.first?["NSPrivacyAccessedAPIType"] as? String
        #expect(type == "NSPrivacyAccessedAPICategoryFileTimestamp")
        #expect(apis.first?["NSPrivacyAccessedAPITypeReasons"] as? [String] == ["C617.1"])
    }
}

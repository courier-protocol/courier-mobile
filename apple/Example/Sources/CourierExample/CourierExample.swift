import CourierMobile
import SwiftUI

/// The smallest app: one switch and the status. The gateway works in the foreground only. A real
/// app must ask for the consent of the user first (docs/design.md, Section 7.5).
@main
struct CourierExample: App {
    // Create the gateway at the start of the app.
    private let gateway = CourierGateway()

    init() { gateway.resume() }

    var body: some Scene {
        WindowGroup { GatewayView(gateway: gateway) }
    }
}

struct GatewayView: View {
    let gateway: CourierGateway
    @State private var enabled = false
    @State private var status: CourierGateway.Status?

    var body: some View {
        Form {
            Toggle(
                "Forward messages of devices near me",
                isOn: Binding(
                    get: { enabled },
                    set: { value in
                        enabled = value
                        gateway.setLimits { $0.enabled = value }
                    }))
            if let status {
                LabeledContent("State", value: text(status))
                LabeledContent("Messages that wait", value: "\(status.storedUplinks)")
                LabeledContent("Messages forwarded", value: "\(status.totals.uplinksForwarded)")
            }
        }
        .task {
            enabled = gateway.limits.enabled
            for await new in gateway.statusUpdates { status = new }
        }
    }

    private func text(_ status: CourierGateway.Status) -> String {
        switch status.state {
        case .off: "Off"
        case .running: "On"
        case .fault: "Stopped after an error. Start the app again"
        case .paused:
            switch status.pause {
            case .bluetoothOff: "Paused. Switch Bluetooth on"
            case .bluetoothDenied: "Paused. Allow Bluetooth in the settings"
            case .bluetoothUnsupported: "This phone has no Bluetooth"
            case .battery, .notCharging: "Paused. Charge the phone"
            case .powerSaver: "Paused in low power mode"
            // Android only.
            case .bluetoothNotDeclared: "Paused"
            case .storage: "Paused. Free some storage on the phone"
            case .background, nil: "Paused"
            }
        }
    }
}

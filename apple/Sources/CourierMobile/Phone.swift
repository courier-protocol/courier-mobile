import CourierMobileCore
import Foundation
import Network

#if canImport(UIKit)
    import UIKit
#endif

/// State of the phone without Bluetooth.
struct Readings: Equatable, Sendable {
    var network = NetworkState.offline
    var batteryPercent: UInt8?
    var charging = false
    var powerSaver = false
    var app = AppState.foreground
}

/// The sensors and the run time in the background.
protocol Phone: AnyObject, Sendable {
    /// Reports the readings on `queue`: once when all are known, and after each change.
    func start(queue: DispatchQueue, report: @escaping @Sendable (Readings) -> Void)
    func stop()
    /// Asks the system for time to work in the background. Returns the time in milliseconds, or
    /// `nil` if the system names no limit. Called on the queue.
    func beginWork() -> UInt32?
    /// The work that `beginWork` announced has ended. Called on the queue.
    func endWork()
}

/// The sensors of this phone. It switches the battery monitoring of `UIDevice` on. On a Mac it reports the network and the low power mode only: the
/// package builds for macOS for its tests.
final class SystemPhone: Phone, @unchecked Sendable {
    // Used on the queue only.
    private var readings = Readings()
    private var hasNetwork = false
    private var hasDevice = false
    private var observers: [any NSObjectProtocol] = []
    private let monitor = NWPathMonitor()

    func start(queue: DispatchQueue, report: @escaping @Sendable (Readings) -> Void) {
        let change: @Sendable (@escaping @Sendable (SystemPhone) -> Void) -> Void = {
            [weak self] apply in
            queue.async { [weak self] in
                guard let self else { return }
                let old = self.isComplete ? self.readings : nil
                apply(self)
                if self.isComplete, self.readings != old { report(self.readings) }
            }
        }
        monitor.pathUpdateHandler = { path in
            let network: NetworkState =
                path.status != .satisfied
                ? .offline : path.isExpensive || path.isConstrained ? .metered : .unmetered
            change {
                $0.readings.network = network
                $0.hasNetwork = true
            }
        }
        monitor.start(queue: queue)
        observe([.NSProcessInfoPowerStateDidChange], change)
        #if canImport(UIKit)
            observe(
                [
                    UIDevice.batteryLevelDidChangeNotification,
                    UIDevice.batteryStateDidChangeNotification,
                    UIApplication.didEnterBackgroundNotification,
                    UIApplication.willEnterForegroundNotification,
                ], change)
        #endif
    }

    private var isComplete: Bool { hasNetwork && hasDevice }

    private func observe(
        _ names: [Notification.Name],
        _ change: @escaping @Sendable (@escaping @Sendable (SystemPhone) -> Void) -> Void
    ) {
        let read: @Sendable (Notification.Name?) -> Void = { name in
            MainActor.assumeIsolated {
                let read = Self.read(after: name)
                #if canImport(UIKit)
                    let app = UIApplication.shared
                    change { $0.task = $0.task ?? BackgroundTask(app) }
                #endif
                change {
                    let network = $0.readings.network
                    $0.readings = read
                    $0.readings.network = network
                    $0.hasDevice = true
                }
            }
        }
        for name in names {
            observers.append(
                NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) {
                    read($0.name)
                })
        }
        DispatchQueue.main.async { read(nil) }
    }

    /// Everything except the network. During `willEnterForeground` the state of the app is still
    /// `background`, so the notification decides.
    @MainActor private static func read(after name: Notification.Name?) -> Readings {
        var r = Readings()
        r.powerSaver = ProcessInfo.processInfo.isLowPowerModeEnabled
        #if canImport(UIKit)
            let device = UIDevice.current
            device.isBatteryMonitoringEnabled = true
            // The level is -1 if it is not known.
            let level = (device.batteryLevel * 100).rounded()
            r.batteryPercent = (0...100).contains(level) ? UInt8(level) : nil
            r.charging = [.charging, .full].contains(device.batteryState)
            let isBackground =
                switch name {
                case UIApplication.willEnterForegroundNotification: false
                case UIApplication.didEnterBackgroundNotification: true
                default: UIApplication.shared.applicationState == .background
                }
            r.app = isBackground ? .background : .foreground
        #endif
        return r
    }

    func stop() {
        monitor.cancel()
        observers.forEach(NotificationCenter.default.removeObserver)
        observers = []
        endWork()
    }

    #if canImport(UIKit)
        private var task: BackgroundTask?
        func beginWork() -> UInt32? { task?.begin() }
        func endWork() { task?.end() }
    #else
        func beginWork() -> UInt32? { nil }
        func endWork() {}
    #endif
}

#if canImport(UIKit)
    /// One background task of the system.
    private final class BackgroundTask: @unchecked Sendable {
        private let app: UIApplication
        private let lock = NSLock()
        private var id = UIBackgroundTaskIdentifier.invalid

        init(_ app: UIApplication) { self.app = app }

        func begin() -> UInt32? {
            let new = app.beginBackgroundTask(withName: "courier-mobile") { [weak self] in
                // The core ended its work two seconds before the end of the run time.
                self?.end()
            }
            replace(new)
            let left = app.backgroundTimeRemaining
            // The system gives the largest number if it sets no limit.
            return left < 3600 ? UInt32(max(0, left) * 1000) : nil
        }

        func end() { replace(.invalid) }

        private func replace(_ new: UIBackgroundTaskIdentifier) {
            let old = lock.withLock {
                defer { id = new }
                return id
            }
            if old != .invalid { app.endBackgroundTask(old) }
        }
    }
#endif

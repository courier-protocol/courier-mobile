import CourierMobileCore
import CourierMobileTestKit
import Foundation
import Testing

@testable import CourierMobile
@testable import CourierMobileSimulation

/// Waits for a condition of another thread.
func wait(
    _ what: Comment, seconds: Double = 120, location: SourceLocation = #_sourceLocation,
    until condition: () -> Bool
) async throws {
    let end = ContinuousClock.now + .seconds(seconds)
    while !condition() {
        try #require(ContinuousClock.now < end, what, sourceLocation: location)
        try await Task.sleep(for: .milliseconds(5))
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
    func carriedServers(now: Timestamp) -> [String] { [] }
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

/// The real core. `prepare` runs before the gateway executes the first step that saves and writes
/// to a device: the step with the first ACK. It returns the number of frames before this step.
final class SavingCore: GatewayCoreProtocol, @unchecked Sendable {
    private let core: GatewayCore
    // On the queue of the gateway only.
    private let prepare: () -> Int
    private let lock = NSLock()
    private var _eventsAfterTheSave: [Event] = []
    private var isSaved = false
    private var _writesBefore = -1
    var writesBefore: Int { lock.withLock { _writesBefore } }
    var eventsAfterTheSave: [Event] { lock.withLock { _eventsAfterTheSave } }

    init(_ core: GatewayCore, prepare: @escaping () -> Int) {
        self.core = core
        self.prepare = prepare
    }

    func handle(now: Timestamp, event: Event) -> Step {
        lock.withLock { if isSaved { _eventsAfterTheSave.append(event) } }
        let step = core.handle(now: now, event: event)
        let hasWrite = step.actions.contains { if case .write = $0 { true } else { false } }
        if case .save = step.actions.first, hasWrite, !isSaved {
            let writes = prepare()
            lock.withLock {
                isSaved = true
                _writesBefore = writes
            }
        }
        return step
    }
    func erase(now: Timestamp) -> Step { core.erase(now: now) }
    func limits() -> Limits { core.limits() }
    func carriedServers(now: Timestamp) -> [String] { core.carriedServers(now: now) }
    func setLimits(now: Timestamp, limits: Limits) -> Step {
        core.setLimits(now: now, limits: limits)
    }
    func status(now: Timestamp) -> Status { core.status(now: now) }
}

/// The consent check passes. A sync fails after the largest number of bytes.
final class GreedyTransport: Transport, @unchecked Sendable {
    private let server: SimServer
    private let lock = NSLock()
    private var _requests = 0
    var requests: Int { lock.withLock { _requests } }

    init(_ server: SimServer) { self.server = server }

    func exchange(_ request: HttpRequest, metered: Bool) async -> (HttpResult, received: UInt64) {
        lock.withLock { _requests += 1 }
        guard request.method == .get else { return (.failed, UInt64(request.maxReceivedBytes)) }
        return (server.exchange(nowMs: Timestamp.now.monoMs, request: request), 4000)
    }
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

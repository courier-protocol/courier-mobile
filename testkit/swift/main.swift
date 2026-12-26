// Runs the generated Swift bindings against the simulated device and server of the test kit:
// device, core, server and back on simulated time. scripts/check-swift.sh compiles and starts it.
import Foundation

let name = "iot.example.com"
let message = Data("from swift".utf8)
var now: UInt64 = 1_000_000

@MainActor func time() -> Timestamp { Timestamp(monoMs: now, unixS: 1_800_000_000 + now / 1000) }

let server = SimServer(name: name, seed: 1)
let device = SimDevice(seed: 1, nowMs: now)
pair(device: device, server: server, nowMs: now)
precondition(device.uplink(nowMs: now, payload: message))

let options = Options(platform: .ios, discovery: .profileL, allowPrivateAddresses: false)
var core = GatewayCore(options: options, saved: nil, now: time())
precondition(core.limits() == defaultLimits() && core.status(now: time()).state == .off)
var limits = defaultLimits()
limits.enabled = true

var file: Data?
var events: [Event] = [.phone(state: PhoneState(
    bluetooth: .ready, network: .unmetered, batteryPercent: 80, charging: false,
    powerSaver: false, app: .foreground, runTimeLeftMs: nil))]
var peer: String?

@MainActor func received(_ out: DeviceOutput, from peer: String) {
    events += out.frames.map { .frame(peer: peer, data: $0) }
    if out.disconnect { events.append(.disconnected(peer: peer)) }
}

@MainActor func execute(_ step: Step) {
    for action in step.actions {
        switch action {
        case .connect(let p, let service, let characteristic):
            precondition(UUID(uuidString: service) != nil && UUID(uuidString: characteristic) != nil)
            if let out = device.connect(nowMs: now, peer: p, attMtu: 185) {
                peer = p
                events.append(.connected(peer: p, attMtu: 185))
                received(out, from: p)
            } else {
                events.append(.connectFailed(peer: p))
            }
        case .write(let p, let frame):
            received(device.write(nowMs: now, frame: frame), from: p)
        case .disconnect:
            device.disconnected(nowMs: now)
            peer = nil
        case .http(let id, let request):
            precondition(!http1Encode(request: request).isEmpty)
            events.append(
                .http(
                    id: id, result: server.exchange(nowMs: now, request: request),
                    receivedBytes: 4000))
        case .save(let state):
            file = state
        case .scan, .requestPosition:
            break
        }
    }
}

execute(core.setLimits(now: time(), limits: limits))
var rounds = 0
while device.responses(payload: message).isEmpty {
    rounds += 1
    precondition(rounds < 20_000, "no response")
    if !events.isEmpty {
        execute(core.handle(now: time(), event: events.removeFirst()))
        continue
    }
    now += 100
    let out = device.tick(nowMs: now)
    if let peer {
        received(out, from: peer)
        events.append(.tick)
    } else if let a = device.advertisement() {
        events.append(.discovered(
            peer: a.peer, serviceUuids: a.serviceUuids, serviceData: a.serviceData, rssi: -60,
            connectable: a.connectable))
    }
}
precondition(server.received() == [message])
precondition(core.status(now: time()).totals.uplinksForwarded > 0)

// A new process continues with the file. A damaged file switches the gateway off.
now += 20_000
execute(core.handle(now: time(), event: .tick))
core = GatewayCore(options: options, saved: file, now: time())
precondition(core.limits().enabled)
core = GatewayCore(options: options, saved: Data(file!.dropLast()), now: time())
precondition(!core.limits().enabled)
print("swift: response after \(rounds) rounds")

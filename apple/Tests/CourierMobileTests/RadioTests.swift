import CoreBluetooth
import CourierMobileCore
import CourierMobileTestKit
import Foundation
import Testing

@testable import CourierMobile

private let service = "11111111-2222-4333-8444-555555555555"

/// The dictionary that CoreBluetooth would give for an advertisement.
func dictionary(_ a: Advertisement) -> [String: Any] {
    let data = a.serviceData.map { (CBUUID(string: $0.uuid), $0.data) }
    return [
        CBAdvertisementDataServiceUUIDsKey: a.serviceUuids.map(CBUUID.init(string:)),
        CBAdvertisementDataServiceDataKey: Dictionary(uniqueKeysWithValues: data),
        CBAdvertisementDataIsConnectable: NSNumber(value: a.connectable),
    ]
}

private final class FakePeripheral: Peripheral {
    let peer: String
    init(_ peer: String) { self.peer = peer }
    var isDisconnected = true
    var free = Int.max
    var isReadyToWrite: Bool { free > 0 }
    var largestWrite = 182
    var written: [Data] = []
    var subscriptions = 0
    func subscribe(service: String, characteristic: String) { subscriptions += 1 }
    func write(_ frame: Data) {
        free -= 1
        written.append(frame)
    }
}

private final class FakeCentral: Central {
    var log: [String] = []
    func start(radio: Radio, queue: DispatchQueue) {}
    func stop() {}
    func scan(serviceUuids: [String], duplicates: Bool) { log.append("scan \(serviceUuids.count)") }
    func stopScan() { log.append("stop") }
    func connect(_ p: any Peripheral) { log.append("connect \(p.peer)") }
    func cancel(_ p: any Peripheral) { log.append("cancel \(p.peer)") }
}

/// The radio with a core that connects to every discovery.
private final class Bench {
    let central = FakeCentral()
    let p = FakePeripheral("a")
    var events: [Event] = []
    var connects = true
    private(set) var radio: Radio!

    init(isOn: Bool = true) {
        radio = Radio(
            central: central,
            report: { [unowned self] event in
                events.append(event)
                if connects, case .discovered(let peer, _, _, _, _) = event { connect(peer) }
            }, reportState: { _ in })
        if isOn { radio.stateChanged(.ready) }
        radio.scan(ScanPlan(serviceUuids: [], serviceDataUuids: [service], duplicates: true))
    }
    func connect(_ peer: String) { radio.connect(peer, service: service, characteristic: service) }
    func discover() {
        radio.discovered(
            p,
            advertisement: [CBAdvertisementDataServiceDataKey: [CBUUID(string: service): Data()]],
            rssi: -50)
    }
    func open() {
        discover()
        radio.connected("a")
        radio.subscribed("a")
        events = []
        central.log = []
    }
}

struct RadioTests {
    @Test func connection() {
        let b = Bench()
        b.discover()
        #expect(b.central.log == ["scan 0", "connect a"])
        b.radio.connected("a")
        #expect(b.p.subscriptions == 1 && b.events.count == 1)
        b.radio.subscribed("a")
        b.radio.subscribed("a")
        #expect(b.events.dropFirst() == [.connected(peer: "a", attMtu: 185)])
        b.radio.received(Data([1]), from: "a")
        b.radio.ended("a")
        b.radio.ended("a")
        #expect(
            b.events.dropFirst(2) == [.frame(peer: "a", data: Data([1])), .disconnected(peer: "a")])
    }

    @Test func notificationBeforeTheConfirmation() {
        let b = Bench()
        b.discover()
        b.radio.connected("a")
        b.radio.received(Data([1]), from: "a")
        b.radio.subscribed("a")
        #expect(
            b.events.dropFirst() == [
                .connected(peer: "a", attMtu: 185), .frame(peer: "a", data: Data([1])),
            ])
    }

    @Test func failureBeforeTheSubscription() {
        let b = Bench()
        b.discover()
        b.radio.connected("a")
        b.radio.failed("a")
        b.radio.ended("a")
        #expect(b.central.log.last == "cancel a")
        #expect(b.events.dropFirst() == [.connectFailed(peer: "a")])
        // Events of a connection that the core ended have no effect.
        b.radio.received(Data([1]), from: "a")
        b.radio.subscribed("a")
        #expect(b.events.count == 2)
    }

    @Test func connectOnlyDuringTheDiscovery() {
        let b = Bench()
        b.connects = false
        b.discover()
        b.connect("a")
        #expect(b.events.last == .connectFailed(peer: "a"))
        // The connection before still ends.
        b.connects = true
        b.p.isDisconnected = false
        b.discover()
        #expect(b.events.last == .connectFailed(peer: "a"))
        #expect(b.central.log == ["scan 0"])
    }

    @Test func writesWaitForTheSystem() {
        let b = Bench()
        b.open()
        b.p.free = 2
        let frames = (1...4).map { Data([$0]) }
        for f in frames { b.radio.write(f, to: "a") }
        #expect(b.p.written == Array(frames[..<2]))
        #expect(b.events == [.writesDone(peer: "a"), .writesDone(peer: "a")])
        b.p.free = 1
        b.radio.readyToWrite("a")
        #expect(b.p.written.count == 3 && b.events.count == 2)
        b.p.free = 5
        b.radio.readyToWrite("a")
        b.radio.readyToWrite("a")
        #expect(b.p.written == frames && b.events.count == 3)
        // No write after the end.
        b.radio.disconnect("a")
        b.radio.write(Data([5]), to: "a")
        b.radio.ended("a")
        #expect(b.p.written == frames && b.events.count == 3 && b.central.log == ["cancel a"])
    }

    @Test func bluetoothOff() {
        let b = Bench(isOn: false)
        // The manager permits no call before the state `poweredOn`.
        #expect(b.central.log.isEmpty)
        b.radio.stateChanged(.ready)
        b.radio.scan(ScanPlan(serviceUuids: [], serviceDataUuids: [service], duplicates: true))
        b.open()
        b.radio.stateChanged(.off)
        #expect(b.events == [.disconnected(peer: "a")])
        b.radio.scan(nil)
        #expect(b.central.log.isEmpty)
    }

    @Test func advertisements() {
        let assigned = "0000fe9f-0000-1000-8000-00805f9b34fb"
        let plan = ScanPlan(
            serviceUuids: [assigned], serviceDataUuids: [service], duplicates: false)
        func event(_ ad: [String: Any], rssi: Int = -50) -> Event? {
            discovery(peer: "a", advertisement: ad, rssi: rssi, plan: plan)
        }
        #expect(event([:]) == nil)
        #expect(event([CBAdvertisementDataServiceUUIDsKey: [CBUUID(string: "180F")]]) == nil)
        #expect(event([CBAdvertisementDataServiceDataKey: "wrong type"]) == nil)
        // Only a UUID, as iOS can report it in the background.
        for key in [
            CBAdvertisementDataServiceUUIDsKey, CBAdvertisementDataOverflowServiceUUIDsKey,
        ] {
            #expect(
                event([key: [CBUUID(string: "FE9F")]], rssi: 127)
                    == .discovered(
                        peer: "a", serviceUuids: [assigned], serviceData: [], rssi: nil,
                        connectable: nil))
        }
        #expect(
            event([
                CBAdvertisementDataServiceDataKey: [CBUUID(string: service): Data([7])],
                CBAdvertisementDataIsConnectable: NSNumber(value: false),
            ])
                == .discovered(
                    peer: "a", serviceUuids: [],
                    serviceData: [ServiceData(uuid: service, data: Data([7]))], rssi: -50,
                    connectable: false))
    }
}

// Runs the generated Kotlin bindings against the simulated device and server of the test kit:
// device, core, server and back on simulated time. scripts/check-kotlin.sh compiles and starts it
// on a Java virtual machine. It uses no class of Android.
import io.github.courier.mobile.core.*
import io.github.courier.mobile.testkit.*

const val NAME = "iot.example.com"

class Run {
    var now = 1_000_000uL
    val message = "from kotlin".toByteArray()
    val server = SimServer(NAME, 1uL)
    val device = SimDevice(1uL, now)
    val options = Options(Platform.ANDROID, DiscoveryFormat.PROFILE_L, false)
    var core = GatewayCore(options, null, time())
    var file: ByteArray? = null
    var peer: String? = null
    val events = ArrayDeque<Event>()

    fun time() = Timestamp(now, 1_800_000_000uL + now / 1000uL)

    fun received(out: DeviceOutput, from: String) {
        out.frames.forEach { events.add(Event.Frame(from, it)) }
        if (out.disconnect) events.add(Event.Disconnected(from))
    }

    fun execute(step: Step) {
        for (a in step.actions) {
            when (a) {
                is Action.Connect -> {
                    val out = device.connect(now, a.peer, 185u)
                    if (out == null) {
                        events.add(Event.ConnectFailed(a.peer))
                    } else {
                        peer = a.peer
                        events.add(Event.Connected(a.peer, 185u))
                        received(out, a.peer)
                    }
                }
                is Action.Write -> received(device.write(now, a.frame), a.peer)
                is Action.Disconnect -> {
                    device.disconnected(now)
                    peer = null
                }
                is Action.Http -> events.add(Event.Http(a.id, server.exchange(now, a.request), 4000uL))
                is Action.Save -> file = a.state
                is Action.Scan, is Action.RequestPosition -> {}
            }
        }
    }

    fun run() {
        pair(device, server, now)
        check(device.uplink(now, message))
        check(core.limits() == defaultLimits() && core.status(time()).state == RunState.OFF)
        execute(core.setLimits(time(), defaultLimits().copy(enabled = true)))
        val phone = PhoneState(
            BluetoothState.READY, NetworkState.UNMETERED, 80u, false, false, AppState.FOREGROUND, null)
        events.add(Event.Phone(phone))
        var rounds = 0
        while (device.responses(message).isEmpty()) {
            check(++rounds < 20_000) { "no response" }
            val e = events.removeFirstOrNull()
            if (e != null) {
                execute(core.handle(time(), e))
                continue
            }
            now += 100uL
            val out = device.tick(now)
            val p = peer
            if (p != null) {
                received(out, p)
                events.add(Event.Tick)
            } else {
                device.advertisement()?.let {
                    events.add(
                        Event.Discovered(it.peer, it.serviceUuids, it.serviceData, -60, it.connectable))
                }
            }
        }
        check(server.received().single().contentEquals(message))
        check(core.status(time()).totals.uplinksForwarded > 0uL)

        // A new process continues with the file. A damaged file switches the gateway off.
        now += 20_000uL
        execute(core.handle(time(), Event.Tick))
        core = GatewayCore(options, file, time())
        check(core.limits().enabled)
        core = GatewayCore(options, file!!.copyOf(file!!.size - 1), time())
        check(!core.limits().enabled)
        println("kotlin: response after $rounds rounds")
    }
}

fun main() = Run().run()

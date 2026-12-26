@file:OptIn(CourierPlatformApi::class)

package io.github.courier.mobile

import io.github.courier.mobile.core.AppState
import io.github.courier.mobile.core.BluetoothState
import io.github.courier.mobile.core.Event
import io.github.courier.mobile.core.HttpRequest
import io.github.courier.mobile.core.HttpResult
import io.github.courier.mobile.core.NetworkState
import io.github.courier.mobile.core.PhoneState
import io.github.courier.mobile.core.ScanPlan
import io.github.courier.mobile.core.Timestamp
import io.github.courier.mobile.testkit.DeviceOutput
import io.github.courier.mobile.testkit.SimDevice
import io.github.courier.mobile.testkit.SimServer
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import kotlin.test.fail

/** Time that a test skipped. */
@Volatile
var skippedMs = 0uL

fun monoMs(): ULong = (System.nanoTime() / 1_000_000).toULong() + skippedMs

val clock = Clock { Timestamp(monoMs(), (System.currentTimeMillis() / 1000).toULong()) }

/** The queue on a thread of this computer. */
class ThreadQueue : SerialQueue {
    private var thread: Thread? = null
    private val executor = Executors.newSingleThreadScheduledExecutor { task ->
        Thread(task, "gateway").also { thread = it }
    }
    val errors = mutableListOf<Throwable>()

    override val isCurrent: Boolean
        get() = Thread.currentThread() === thread

    private fun guarded(task: () -> Unit) = Runnable {
        try {
            task()
        } catch (e: Throwable) {
            synchronized(errors) { errors.add(e) }
        }
    }

    override fun post(task: () -> Unit): Boolean {
        if (executor.isShutdown) return false
        executor.execute(guarded(task))
        return true
    }

    override fun schedule(delayMs: Long, task: () -> Unit): () -> Unit {
        if (executor.isShutdown) return {}
        val future = executor.schedule(guarded(task), delayMs, TimeUnit.MILLISECONDS)
        return { future.cancel(false) }
    }

    override fun shutdown() {
        executor.shutdown()
    }
}

/** A queue with a clock that the test moves. */
class ManualQueue : SerialQueue {
    var now = 0L
    private val tasks = mutableListOf<Pair<Long, () -> Unit>>()
    override val isCurrent = true

    override fun post(task: () -> Unit): Boolean {
        task()
        return true
    }

    override fun schedule(delayMs: Long, task: () -> Unit): () -> Unit {
        val entry = (now + delayMs) to task
        tasks.add(entry)
        return { tasks.remove(entry) }
    }

    override fun shutdown() {}

    fun advance(ms: Long) {
        val end = now + ms
        while (true) {
            val next = tasks.filter { it.first <= end }.minByOrNull { it.first } ?: break
            tasks.remove(next)
            now = next.first
            next.second()
        }
        now = end
    }
}

/** Bluetooth with one simulated device in range. */
class SimRadio(private val queue: SerialQueue, private val device: SimDevice?) : Radio {
    private var report: (Event) -> Unit = {}
    private var peer: String? = null
    var plan: ScanPlan? = null
        private set
    var connects = 0
        private set
    var writes = 0
        private set

    override fun start(report: (Event) -> Unit) {
        this.report = report
        tick()
    }

    private fun tick() {
        queue.schedule(20) { tick() }
        val device = device ?: return
        val connected = peer
        if (connected != null) {
            received(connected, device.tick(monoMs()))
        } else if (plan != null) {
            val a = device.advertisement() ?: return
            report(Event.Discovered(a.peer, a.serviceUuids, a.serviceData, -60, a.connectable))
        } else {
            device.tick(monoMs())
        }
    }

    private fun received(from: String, out: DeviceOutput) {
        out.frames.forEach { frame -> queue.post { report(Event.Frame(from, frame)) } }
        if (out.disconnect) {
            queue.post {
                drop()
                report(Event.Disconnected(from))
            }
        }
    }

    private fun drop() {
        peer = null
        device?.disconnected(monoMs())
    }

    override fun scan(plan: ScanPlan?) {
        this.plan = plan
    }

    override fun connect(peer: String, serviceUuid: String, characteristicUuid: String) {
        connects++
        val out = device?.connect(monoMs(), peer, 185u)
        // A failure is reported inside the call: the engine must not start a call inside a step.
        if (out == null) return report(Event.ConnectFailed(peer))
        this.peer = peer
        queue.post {
            report(Event.Connected(peer, 185u))
            received(peer, out)
        }
    }

    override fun write(peer: String, frame: ByteArray) {
        writes++
        if (peer != this.peer) return
        received(peer, device!!.write(monoMs(), frame))
        queue.post { report(Event.WritesDone(peer)) }
    }

    override fun disconnect(peer: String) {
        if (peer == this.peer) drop()
    }
}

/** The simulated server without a network. */
class SimTransport(private val server: SimServer) : Transport {
    var networkChanges = 0

    override fun exchange(request: HttpRequest, done: (HttpResult, ULong) -> Unit) {
        done(server.exchange(monoMs(), request), 4000uL)
    }

    override fun networkChanged() {
        networkChanges++
    }

    override fun close() {}
}

class FakeSensors(var state: PhoneState = phone()) : Sensors {
    private var listener: ((PhoneState) -> Unit)? = null
    var changeNetwork: () -> Unit = {}
        private set

    override fun start(onState: (PhoneState) -> Unit, onNetworkChange: () -> Unit) {
        listener = onState
        changeNetwork = onNetworkChange
        onState(state)
    }

    override fun refresh() {
        listener?.invoke(state)
    }

    override fun stop() {
        listener = null
    }

    /** From the test thread. */
    fun change(next: PhoneState) {
        state = next
        listener?.invoke(next)
    }
}

fun phone(
    network: NetworkState = NetworkState.UNMETERED,
    app: AppState = AppState.FOREGROUND,
) = PhoneState(BluetoothState.READY, network, 80u, false, false, app, null)

fun await(what: String, condition: () -> Boolean) {
    val end = System.nanoTime() + 30_000_000_000
    while (!condition()) {
        if (System.nanoTime() > end) fail("no $what after 30 s")
        Thread.sleep(10)
    }
}

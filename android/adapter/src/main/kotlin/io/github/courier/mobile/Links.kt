@file:OptIn(CourierPlatformApi::class)

package io.github.courier.mobile

import io.github.courier.mobile.core.Event

/** One GATT client of the platform. Each function starts one operation. `false`: not started. */
@CourierPlatformApi
public interface GattPort {
    public fun requestMtu(mtu: Int): Boolean

    public fun discoverServices(): Boolean

    public fun enableNotifications(serviceUuid: String, characteristicUuid: String): Boolean

    /** Write Without Response. The platform confirms with [GattLink.onWritten]. */
    public fun write(frame: ByteArray): Boolean

    /** Ends the connection or the attempt and releases the object. No callback follows. */
    public fun close()
}

/**
 * The steps of one connection. A GATT client runs one operation at a time, so the steps follow
 * each other: connect, MTU, services, notifications, then one write after the other.
 *
 * All functions are called on the queue.
 */
@CourierPlatformApi
public class GattLink internal constructor(
    public val peer: String,
    private val serviceUuid: String,
    private val characteristicUuid: String,
    private val queue: SerialQueue,
    private val report: (Event) -> Unit,
    private val released: (GattLink) -> Unit,
) {
    private enum class Phase { CONNECTING, MTU, SERVICES, NOTIFICATIONS, READY, CLOSING, CLOSED }

    private var phase = Phase.CONNECTING
    private var port: GattPort? = null
    private var mtu = MTU_MIN
    private val early = ArrayDeque<ByteArray>()
    private val writes = ArrayDeque<ByteArray>()
    private var writing = false
    private var cancelFlush: () -> Unit = {}

    internal fun attach(port: GattPort?) {
        this.port = port
        if (port == null) fail()
    }

    public fun onConnected() {
        if (phase != Phase.CONNECTING) return
        phase = Phase.MTU
        if (port?.requestMtu(MTU_WANTED) != true) discover()
    }

    /** `null`: the request failed. */
    public fun onMtu(value: Int?) {
        if (value != null) mtu = value.coerceIn(MTU_MIN, MTU_MAX)
        when (phase) {
            Phase.MTU -> discover()
            Phase.READY -> report(Event.MtuChanged(peer, mtu.toUShort()))
            else -> {}
        }
    }

    public fun onServices(ok: Boolean) {
        if (phase != Phase.SERVICES) return
        phase = Phase.NOTIFICATIONS
        if (!ok || port?.enableNotifications(serviceUuid, characteristicUuid) != true) fail()
    }

    public fun onNotificationsEnabled(ok: Boolean) {
        if (phase != Phase.NOTIFICATIONS) return
        if (!ok) return fail()
        phase = Phase.READY
        report(Event.Connected(peer, mtu.toUShort()))
        while (phase == Phase.READY && early.isNotEmpty()) {
            report(Event.Frame(peer, early.removeFirst()))
        }
    }

    public fun onNotification(data: ByteArray) {
        when (phase) {
            Phase.READY -> report(Event.Frame(peer, data))
            // The device can send before the platform confirms the subscription.
            Phase.NOTIFICATIONS -> if (early.size < EARLY_MAX) early.add(data)
            else -> {}
        }
    }

    public fun onWritten(ok: Boolean) {
        if (!writing || phase == Phase.CLOSED) return
        writing = false
        if (!ok) return fail()
        next()
        if (writing || writes.isNotEmpty()) return
        when (phase) {
            Phase.CLOSING -> release()
            Phase.READY -> report(Event.WritesDone(peer))
            else -> {}
        }
    }

    public fun onDisconnected() {
        fail()
    }

    internal fun write(frame: ByteArray) {
        if (phase != Phase.READY) return
        writes.add(frame)
        next()
    }

    /** The core ends the connection. Frames that wait go out first. */
    internal fun close() {
        if (phase == Phase.CLOSED || phase == Phase.CLOSING) return
        if (writing || writes.isNotEmpty()) {
            phase = Phase.CLOSING
            cancelFlush = queue.schedule(FLUSH_MS) { release() }
        } else {
            release()
        }
    }

    internal fun release() {
        if (phase == Phase.CLOSED) return
        phase = Phase.CLOSED
        cancelFlush()
        writes.clear()
        early.clear()
        port?.close()
        port = null
        released(this)
    }

    private fun discover() {
        phase = Phase.SERVICES
        if (port?.discoverServices() != true) fail()
    }

    private fun next() {
        if (writing) return
        val frame = writes.removeFirstOrNull() ?: return
        writing = true
        if (port?.write(frame) != true) fail()
    }

    private fun fail() {
        val before = phase
        if (before == Phase.CLOSED) return
        release()
        when (before) {
            // The core asked for the end and knows it.
            Phase.CLOSING -> {}
            Phase.READY -> report(Event.Disconnected(peer))
            else -> report(Event.ConnectFailed(peer))
        }
    }

    private companion object {
        const val MTU_MIN = 23
        const val MTU_WANTED = 517

        // A characteristic value has at most 512 bytes, and a write has 3 bytes of ATT header.
        const val MTU_MAX = 515
        const val EARLY_MAX = 32
        const val FLUSH_MS = 1000L
    }
}

/** The connections of the radio. `open` creates the GATT client and starts the connection. */
@CourierPlatformApi
public class Links(
    private val queue: SerialQueue,
    private val report: (Event) -> Unit,
    private val open: (GattLink) -> GattPort?,
) {
    private val links = mutableMapOf<String, GattLink>()

    public fun connect(peer: String, serviceUuid: String, characteristicUuid: String) {
        links[peer]?.release()
        val link = GattLink(peer, serviceUuid, characteristicUuid, queue, report) {
            links.remove(it.peer, it)
        }
        links[peer] = link
        link.attach(open(link))
    }

    public fun write(peer: String, frame: ByteArray) {
        links[peer]?.write(frame)
    }

    public fun disconnect(peer: String) {
        links[peer]?.close()
    }
}

@file:OptIn(CourierPlatformApi::class)

package io.github.courier.mobile

import io.github.courier.mobile.core.AppState
import io.github.courier.mobile.core.BluetoothState
import io.github.courier.mobile.core.Event
import io.github.courier.mobile.core.NetworkState
import io.github.courier.mobile.core.ScanPlan
import java.io.File
import java.nio.file.Files
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNull

private const val PEER = "AA:BB:CC:DD:EE:FF"

class LinksTest {
    private class Port(val answers: MutableList<String>) : GattPort {
        var writeStarts = true
        override fun requestMtu(mtu: Int) = answers.add("mtu $mtu")
        override fun discoverServices() = answers.add("services")
        override fun enableNotifications(serviceUuid: String, characteristicUuid: String) =
            answers.add("subscribe")
        override fun write(frame: ByteArray): Boolean {
            answers.add("write ${frame.single()}")
            return writeStarts
        }
        override fun close() {
            answers.add("close")
        }
    }

    private val queue = ManualQueue()
    private val did = mutableListOf<String>()
    private val events = mutableListOf<Event>()
    private val port = Port(did)
    private lateinit var link: GattLink
    private val links = Links(queue, { events.add(it) }) {
        link = it
        port
    }

    private fun ready() {
        links.connect(PEER, "service", "characteristic")
        link.onConnected()
        link.onMtu(517)
        link.onServices(true)
        link.onNotificationsEnabled(true)
    }

    private fun names() = events.map { it.javaClass.simpleName }

    @Test
    fun stepsFollowEachOther() {
        links.connect(PEER, "service", "characteristic")
        link.onConnected()
        assertEquals(listOf("mtu 517"), did)
        link.onMtu(null)
        link.onServices(true)
        // A frame before the confirmation of the subscription comes after `Connected`.
        link.onNotification(byteArrayOf(9))
        assertEquals(emptyList<Event>(), events)
        link.onNotificationsEnabled(true)
        assertEquals(listOf("mtu 517", "services", "subscribe"), did)
        assertEquals(Event.Connected(PEER, 23u), events[0])
        assertContentEquals(byteArrayOf(9), (events[1] as Event.Frame).data)
    }

    @Test
    fun theMtuFitsTheLargestValue() {
        ready()
        assertEquals(Event.Connected(PEER, 515u), events.single())
    }

    @Test
    fun oneWriteAtATime() {
        ready()
        events.clear()
        did.clear()
        links.write(PEER, byteArrayOf(1))
        links.write(PEER, byteArrayOf(2))
        assertEquals(listOf("write 1"), did)
        link.onWritten(true)
        assertEquals(emptyList<Event>(), events)
        link.onWritten(true)
        assertEquals(listOf("write 1", "write 2"), did)
        assertEquals(listOf<Event>(Event.WritesDone(PEER)), events)
    }

    @Test
    fun aDisconnectSendsTheWaitingFramesFirst() {
        ready()
        events.clear()
        did.clear()
        links.write(PEER, byteArrayOf(1))
        links.write(PEER, byteArrayOf(2))
        links.disconnect(PEER)
        link.onWritten(true)
        link.onWritten(true)
        assertEquals(listOf("write 1", "write 2", "close"), did)
        assertEquals(emptyList<Event>(), events)
    }

    @Test
    fun aDisconnectDoesNotWaitForEver() {
        ready()
        did.clear()
        links.write(PEER, byteArrayOf(1))
        links.disconnect(PEER)
        queue.advance(1000)
        assertEquals(listOf("write 1", "close"), did)
    }

    @Test
    fun failuresAreReportedOnce() {
        links.connect(PEER, "service", "characteristic")
        link.onDisconnected()
        link.onDisconnected()
        assertEquals(listOf("ConnectFailed"), names())
        events.clear()
        ready()
        events.clear()
        port.writeStarts = false
        links.write(PEER, byteArrayOf(1))
        link.onDisconnected()
        assertEquals(listOf("Disconnected"), names())
    }

    @Test
    fun aMissingServiceFailsTheAttempt() {
        links.connect(PEER, "service", "characteristic")
        link.onConnected()
        link.onMtu(185)
        link.onServices(false)
        assertEquals(listOf("ConnectFailed"), names())
        assertEquals("close", did.last())
    }

    @Test
    fun noClientObjectFailsTheAttempt() {
        Links(queue, { events.add(it) }) { null }.connect(PEER, "service", "characteristic")
        assertEquals(listOf("ConnectFailed"), names())
    }
}

class ScanScheduleTest {
    private val queue = ManualQueue()
    private val starts = mutableListOf<Long>()
    private var stops = 0
    private var works = true
    private val schedule = ScanSchedule(
        queue,
        { queue.now },
        { starts.add(queue.now); works },
        { stops++ },
    )

    private fun plan(uuid: String) = ScanPlan(emptyList(), listOf(uuid), true)

    @Test
    fun theSamePlanDoesNotStartAgain() {
        schedule.set(plan("a"))
        schedule.set(plan("a"))
        assertEquals(1, starts.size)
        schedule.set(null)
        assertEquals(1, stops)
    }

    @Test
    fun atMostFiveStartsInThirtySeconds() {
        repeat(20) {
            schedule.set(plan("$it"))
            schedule.set(null)
        }
        schedule.set(plan("last"))
        assertEquals(5, starts.size)
        queue.advance(29_999)
        assertEquals(5, starts.size)
        queue.advance(1)
        assertEquals(6, starts.size)
    }

    @Test
    fun aLongScanStartsAgain() {
        schedule.set(plan("a"))
        queue.advance(26 * 60_000L)
        assertEquals(listOf(0L, 25 * 60_000L), starts)
        assertEquals(1, stops)
    }

    @Test
    fun aFailedStartIsRepeated() {
        works = false
        schedule.set(plan("a"))
        works = true
        queue.advance(30_000)
        assertEquals(2, starts.size)
        schedule.failed()
        queue.advance(30_000)
        assertEquals(3, starts.size)
    }
}

class PhoneRulesTest {
    @Test
    fun network() {
        assertEquals(NetworkState.OFFLINE, networkState(false, true, false))
        assertEquals(NetworkState.METERED, networkState(true, false, false))
        assertEquals(NetworkState.METERED, networkState(true, true, true))
        assertEquals(NetworkState.UNMETERED, networkState(true, true, false))
    }

    @Test
    fun aChangeOfTheConfigurationStaysInTheForeground() {
        val queue = ManualQueue()
        val changes = mutableListOf<AppState>()
        val tracker = ForegroundTracker(queue) { changes.add(it) }
        tracker.activityStarted()
        tracker.activityStopped()
        queue.advance(100)
        tracker.activityStarted()
        queue.advance(5000)
        assertEquals(listOf(AppState.FOREGROUND), changes)
        tracker.activityStopped()
        queue.advance(700)
        assertEquals(listOf(AppState.FOREGROUND, AppState.BACKGROUND), changes)
    }

    @Test
    fun theStateFile() {
        val directory = Files.createTempDirectory("courier").toFile()
        val store = FileStore(File(directory, "courier"))
        assertNull(store.read())
        store.write(byteArrayOf(1, 2))
        store.write(byteArrayOf(3))
        assertContentEquals(byteArrayOf(3), store.read())
        assertEquals(listOf("state"), File(directory, "courier").list()!!.toList())
        store.write(byteArrayOf())
        assertNull(store.read())
        directory.deleteRecursively()
    }
}

class BluetoothStateTest {
    private val missing = Permission(declared = false)
    private val denied = Permission(declared = true)
    private val granted = Permission(declared = true, granted = true)
    private val flagged = granted.copy(neverForLocation = true)

    private fun state(sdk: Int, scan: Permission, location: Permission, enabled: Boolean = true) =
        bluetoothState(sdk, true, enabled, scan, granted, location)

    @Test
    fun android12NeedsTheFlagOrTheLocation() {
        for (sdk in listOf(31, 36)) {
            assertEquals(BluetoothState.NOT_DECLARED, state(sdk, granted, missing))
            // The user cannot correct it, so it comes before the decisions of the user.
            assertEquals(BluetoothState.NOT_DECLARED, state(sdk, denied, missing, enabled = false))
            assertEquals(BluetoothState.DENIED, state(sdk, granted, denied))
            assertEquals(BluetoothState.READY, state(sdk, granted, granted))
            assertEquals(BluetoothState.READY, state(sdk, flagged, missing))
            assertEquals(BluetoothState.READY, state(sdk, flagged, denied))
            assertEquals(BluetoothState.DENIED, state(sdk, flagged.copy(granted = false), missing))
            assertEquals(BluetoothState.OFF, state(sdk, flagged, missing, enabled = false))
            assertEquals(
                BluetoothState.DENIED,
                bluetoothState(sdk, true, true, flagged, denied, missing),
            )
        }
    }

    @Test
    fun android10And11NeedTheLocation() {
        for (sdk in listOf(29, 30)) {
            assertEquals(BluetoothState.NOT_DECLARED, state(sdk, flagged, missing))
            assertEquals(BluetoothState.DENIED, state(sdk, missing, denied))
            assertEquals(BluetoothState.READY, state(sdk, missing, granted))
        }
    }

    @Test
    fun aPhoneWithoutBluetooth() {
        val state = bluetoothState(31, false, false, missing, missing, missing)
        assertEquals(BluetoothState.UNSUPPORTED, state)
    }
}

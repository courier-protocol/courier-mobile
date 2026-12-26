@file:OptIn(CourierPlatformApi::class)

package io.github.courier.mobile

import io.github.courier.mobile.core.AppState
import io.github.courier.mobile.core.Action
import io.github.courier.mobile.core.Event
import io.github.courier.mobile.core.GatewayCore
import io.github.courier.mobile.core.GatewayCoreInterface
import io.github.courier.mobile.core.HttpRequest
import io.github.courier.mobile.core.HttpResult
import io.github.courier.mobile.core.LocationUse
import io.github.courier.mobile.core.NetworkState
import io.github.courier.mobile.core.Options
import io.github.courier.mobile.core.PauseReason
import io.github.courier.mobile.core.Position
import io.github.courier.mobile.core.RunState
import io.github.courier.mobile.core.Status
import io.github.courier.mobile.core.Step
import io.github.courier.mobile.core.Timestamp
import io.github.courier.mobile.testkit.ServerMode
import io.github.courier.mobile.testkit.SimDevice
import io.github.courier.mobile.testkit.SimServer
import io.github.courier.mobile.testkit.TlsServer
import io.github.courier.mobile.testkit.pair
import java.io.File
import java.io.IOException
import java.nio.file.Files
import kotlin.test.AfterTest
import kotlin.test.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking

private const val NAME = "iot.example.com"

class GatewayTest {
    private val directory: File = Files.createTempDirectory("courier").toFile()
    private val server = SimServer(NAME, 1uL)
    private val device = SimDevice(1uL, monoMs()).also { pair(it, server, monoMs()) }
    private val message = "from kotlin".toByteArray()
    private val queues = mutableListOf<ThreadQueue>()
    private val open = mutableListOf<CourierGateway>()

    private class Phone(
        val gateway: CourierGateway,
        val queue: ThreadQueue,
        val radio: SimRadio,
        val sensors: FakeSensors,
    )

    /** One process of an app on the same directory. */
    private fun process(
        state: io.github.courier.mobile.core.PhoneState = phone(),
        device: SimDevice? = this.device,
        transport: Transport = SimTransport(server),
        configuration: Configuration = Configuration(),
        store: Store = FileStore(directory),
        makeCore: (Options, ByteArray?, Timestamp) -> GatewayCoreInterface = ::GatewayCore,
    ): Phone {
        val queue = ThreadQueue().also(queues::add)
        val radio = SimRadio(queue, device)
        val sensors = FakeSensors(state)
        val parts = PlatformParts(queue, clock, radio, transport, store, sensors, makeCore)
        val gateway = CourierGateway(configuration, parts).also(open::add)
        return Phone(gateway, queue, radio, sensors)
    }

    /**
     * A message of the device that waits in the phone. The device and the server need one
     * exchange first: before it, the phone only carries the handshake.
     */
    private fun storeAMessage(p: Phone) {
        val hello = "hello".toByteArray()
        assertTrue(device.uplink(monoMs(), hello))
        p.gateway.setLimits { it.copy(enabled = true) }
        await("first response") { device.responses(hello).isNotEmpty() }
        await("end of the session") { p.gateway.status.value.openSessions == 0u }
        p.queue.sync { p.sensors.change(phone(network = NetworkState.OFFLINE)) }
        // The gateway does not connect to the same device again for 60 s.
        skippedMs += 61_000uL
        assertTrue(device.uplink(monoMs(), message))
        await("stored uplink") {
            val s = p.queue.sync { p.gateway.status.value }
            s.storedUplinks == 1u && s.openSessions == 0u
        }
    }

    @AfterTest
    fun end() {
        open.forEach { it.close() }
        queues.forEach { assertEquals(emptyList<Throwable>(), it.errors) }
        directory.deleteRecursively()
    }

    @Test
    fun offByDefault() {
        val p = process()
        p.gateway.resume()
        Thread.sleep(200)
        assertEquals(RunState.OFF, p.gateway.status.value.state)
        assertNull(p.queue.sync { p.radio.plan })
        assertFalse(p.gateway.limits.enabled)
    }

    @Test
    fun messageFromDeviceToServerAndBack() {
        assertTrue(device.uplink(monoMs(), message))
        val p = process()
        p.gateway.setLimits { it.copy(enabled = true) }
        assertTrue(p.gateway.limits.enabled)
        await("response") { device.responses(message).isNotEmpty() }
        assertContentEquals(message, server.received().single())
        await("status") { p.gateway.status.value.totals.uplinksForwarded > 0uL }
        assertTrue(File(directory, "state").length() > 0)
    }

    @Test
    fun messageThroughHttps() {
        TlsServer(server, NAME, ServerMode.COURIER).use { https ->
            val configuration = Configuration(
                additionalTrustAnchors = listOf(https.caCertificate()),
                fixedAddresses = mapOf(NAME to FixedAddress("127.0.0.1", https.port().toInt())),
                allowPrivateAddresses = true,
            )
            val transport = OkHttpTransport(configuration, { true }, { emptyList() })
            assertTrue(device.uplink(monoMs(), message))
            val p = process(transport = transport, configuration = configuration)
            p.gateway.setLimits { it.copy(enabled = true) }
            await("response") { device.responses(message).isNotEmpty() }
            assertContentEquals(message, server.received().single())
        }
    }

    @Test
    fun anotherNetworkReachesTheTransport() {
        val transport = SimTransport(server)
        val p = process(device = null, transport = transport)
        p.gateway.resume()
        p.queue.sync { p.sensors.changeNetwork() }
        assertEquals(1, transport.networkChanges)
    }

    @Test
    fun aClosedGatewayDoesNotBlock() = runBlocking<Unit> {
        val p = process(device = null)
        p.gateway.close()
        p.gateway.close()
        assertFalse(p.gateway.deliverStored(1.seconds))
        assertFailsWith<IllegalStateException> { p.gateway.limits }
    }

    @Test
    fun aNewProcessSendsTheStoredUplink() {
        val first = process()
        storeAMessage(first)
        first.gateway.close()
        assertEquals(1, server.received().size)

        val second = process(device = null)
        second.gateway.resume()
        await("uplink at the server") { server.received().size == 2 }
        assertContentEquals(message, server.received().last())
    }

    @Test
    fun aBackgroundTaskDeliversStoredMessages() = runBlocking {
        val p = process()
        storeAMessage(p)
        p.queue.sync { p.sensors.change(phone(NetworkState.OFFLINE, AppState.BACKGROUND)) }
        assertEquals(PauseReason.BACKGROUND, p.gateway.status.value.pause)
        assertFalse(p.gateway.deliverStored(5.seconds))
        p.queue.sync { p.sensors.change(phone(NetworkState.UNMETERED, AppState.BACKGROUND)) }
        assertTrue(p.gateway.deliverStored(20.seconds))
        assertContentEquals(message, server.received().last())
    }

    @Test
    fun aDamagedFileSwitchesTheGatewayOff() {
        val first = process(device = null)
        first.gateway.setLimits { it.copy(enabled = true) }
        first.gateway.close()
        assertTrue(process(device = null).gateway.limits.enabled)
        val file = File(directory, "state")
        file.writeBytes(file.readBytes().dropLast(1).toByteArray())
        assertFalse(process(device = null).gateway.limits.enabled)
    }

    @Test
    fun eraseKeepsTheLimits() {
        assertTrue(device.uplink(monoMs(), message))
        val p = process(state = phone(network = NetworkState.OFFLINE))
        p.gateway.setLimits { it.copy(enabled = true) }
        await("stored uplink") { p.gateway.status.value.storedUplinks == 1u }
        p.gateway.erase()
        assertTrue(p.gateway.limits.enabled)
        await("empty cache") { p.gateway.status.value.storedUplinks == 0u }
    }

    /** The gateway asks for one position after a pickup. */
    @Test
    fun positionAfterAPickup() {
        val p = process()
        val asked = java.util.concurrent.atomic.AtomicInteger()
        val scope = CoroutineScope(Dispatchers.Default)
        scope.launch {
            p.gateway.positionRequests.collect {
                asked.incrementAndGet()
                p.gateway.setPosition(Position(48.137154, 11.576124, 12u, 0u))
            }
        }
        // The collector exists before the first request.
        Thread.sleep(100)
        assertTrue(device.uplink(monoMs(), message))
        p.gateway.setLimits { it.copy(enabled = true, location = LocationUse.EXACT) }
        await("response") { device.responses(message).isNotEmpty() }
        await("server") { p.gateway.carriedServers == listOf(NAME) }
        assertEquals(1, asked.get())
        scope.cancel()
    }

    /** The core stops after an error in `status`. The gateway fetches the actions for it at once. */
    @Test
    fun anErrorInTheStatusStopsTheWork() {
        var ticks = 0
        var fault = false
        val core = { options: Options, saved: ByteArray?, now: Timestamp ->
            val real = GatewayCore(options, saved, now)
            object : GatewayCoreInterface by real {
                override fun handle(now: Timestamp, event: Event): Step {
                    if (fault && event == Event.Tick) ticks++
                    return real.handle(now, event)
                }

                override fun status(now: Timestamp): Status = real.status(now).let {
                    if (fault) it.copy(state = RunState.FAULT) else it
                }
            }
        }
        val p = process(device = null, makeCore = core)
        p.queue.sync { fault = true }
        p.gateway.setLimits { it.copy(enabled = true) }
        await("a call that returns a step") { p.queue.sync { ticks } == 1 }
        assertEquals(RunState.FAULT, p.gateway.status.value.state)
    }

    /** A device must not get an ACK if the phone could not store its message. The app is open. */
    @Test
    fun noAckAfterAFailedSave() {
        var fails = false
        var writes = -1
        lateinit var radio: SimRadio
        val after = mutableListOf<Event>()
        val file = FileStore(directory)
        val store = object : Store by file {
            override fun write(state: ByteArray) {
                if (fails) throw IOException("no space")
                file.write(state)
            }
        }
        // The first step that saves and writes to a device has the first ACK. Its save fails.
        val core = { options: Options, saved: ByteArray?, now: Timestamp ->
            val real = GatewayCore(options, saved, now)
            object : GatewayCoreInterface by real {
                override fun handle(now: Timestamp, event: Event): Step {
                    if (fails) after += event
                    val step = real.handle(now, event)
                    val isAck = step.actions.firstOrNull() is Action.Save && step.actions.any { it is Action.Write }
                    if (writes < 0 && isAck) {
                        fails = true
                        writes = radio.writes
                    }
                    return step
                }
            }
        }
        val p = process(store = store, makeCore = core)
        radio = p.radio
        assertTrue(device.uplink(monoMs(), message))
        p.gateway.setLimits { it.copy(enabled = true) }
        await("pause") { p.gateway.status.value.pause == PauseReason.STORAGE }
        p.queue.sync {
            assertEquals(Event.SaveFailed, after.first())
            assertEquals(writes, p.radio.writes)
            assertNull(p.radio.plan)
            fails = false
        }
        // The gateway tries again after 10 s.
        await("another attempt") { p.gateway.status.value.state == RunState.RUNNING }
    }

    /**
     * The storage is full, and the app starts again and again on a mobile network. A request would
     * not be in the count of the day, and a connection not in the count of the hour.
     */
    @Test
    fun noRequestAndNoConnectionWithoutTheCount() {
        val first = process()
        storeAMessage(first)
        first.gateway.setLimits { it.copy(metered = true) }
        first.gateway.close()
        val file = FileStore(directory)
        val full = object : Store by file {
            override fun write(state: ByteArray): Unit = throw IOException("no space")
        }
        var requests = 0
        val transport = object : Transport {
            override fun exchange(request: HttpRequest, done: (HttpResult, ULong) -> Unit) {
                requests++
            }
            override fun networkChanged() {}
            override fun close() {}
        }
        for (network in listOf(NetworkState.METERED, NetworkState.OFFLINE)) {
            val p = process(state = phone(network = network), transport = transport, store = full)
            p.gateway.resume()
            // The hold-down ends. The device offers its message again.
            skippedMs += 61_000uL
            await("pause") { p.gateway.status.value.pause == PauseReason.STORAGE }
            p.queue.sync {
                assertEquals(0, p.radio.connects)
                assertEquals(0, requests)
                assertEquals(1u, p.gateway.status.value.storedUplinks)
            }
            p.gateway.close()
        }
    }

    @Test
    fun anExchangeWithoutAResultDoesNotBlockADelivery() = runBlocking<Unit> {
        val silent = object : Transport {
            override fun exchange(request: HttpRequest, done: (HttpResult, ULong) -> Unit) {}
            override fun networkChanged() {}
            override fun close() {}
        }
        assertTrue(device.uplink(monoMs(), message))
        val p = process(transport = silent)
        p.gateway.setLimits { it.copy(enabled = true) }
        await("stored uplink") { p.gateway.status.value.storedUplinks == 1u }
        assertFalse(p.gateway.deliverStored(1.seconds))
    }
}

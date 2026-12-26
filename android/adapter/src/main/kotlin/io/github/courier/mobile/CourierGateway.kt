@file:OptIn(CourierPlatformApi::class)

package io.github.courier.mobile

import io.github.courier.mobile.core.Action
import io.github.courier.mobile.core.AppState
import io.github.courier.mobile.core.BluetoothState
import io.github.courier.mobile.core.DiscoveryFormat
import io.github.courier.mobile.core.Event
import io.github.courier.mobile.core.GatewayCoreInterface
import io.github.courier.mobile.core.HttpResult
import io.github.courier.mobile.core.Limits
import io.github.courier.mobile.core.Options
import io.github.courier.mobile.core.PhoneState
import io.github.courier.mobile.core.Platform
import io.github.courier.mobile.core.Position
import io.github.courier.mobile.core.RunState
import io.github.courier.mobile.core.Status
import io.github.courier.mobile.core.Step
import java.util.concurrent.atomic.AtomicBoolean
import kotlin.coroutines.resume
import kotlin.time.Duration
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.suspendCancellableCoroutine

/**
 * A Courier gateway. It is off until the app enables it with [setLimits].
 *
 * Make one object per process. The functions can be called from any thread. Some of them wait
 * for the queue of the gateway for a short time.
 */
public class CourierGateway @CourierPlatformApi constructor(
    configuration: Configuration,
    parts: PlatformParts,
) {
    private val queue = parts.queue
    private val clock = parts.clock
    private val radio = parts.radio
    private val transport = parts.transport
    private val store = parts.store
    private val sensors = parts.sensors

    private val core: GatewayCoreInterface
    private val statusFlow: MutableStateFlow<Status>
    private val positionFlow = MutableSharedFlow<Unit>(
        extraBufferCapacity = 1,
        onBufferOverflow = BufferOverflow.DROP_OLDEST,
    )

    // All fields below belong to the queue.
    private var started = false
    private var closed = false
    private val closing = AtomicBoolean()
    private val calls = ArrayDeque<() -> Step>()
    private var running = false
    private var cancelTimer: (() -> Unit)? = null
    private var phone: PhoneState? = null
    private var sent: PhoneState? = null
    private var idle = true
    private var faultHandled = false
    private val deliveries = mutableListOf<Delivery>()

    private class Delivery(val deadlineMs: Long, val done: (Boolean) -> Unit) {
        var cancel: () -> Unit = {}
    }

    init {
        val options = Options(
            Platform.ANDROID,
            DiscoveryFormat.PROFILE_L,
            configuration.allowPrivateAddresses,
        )
        val (newCore, status) = queue.sync {
            val c = parts.makeCore(options, store.read(), clock.now())
            c to c.status(clock.now())
        }
        core = newCore
        statusFlow = MutableStateFlow(status)
    }

    /** Status and counters. */
    public val status: StateFlow<Status>
        get() = statusFlow.asStateFlow()

    /** The limits that apply. */
    public val limits: Limits
        get() = queue.sync { core.limits() }

    /** Continues with the stored limits. Call it at every start of the app. */
    public fun resume() {
        queue.sync { start() }
    }

    /** Changes the limits of the user, for example `setLimits { it.copy(enabled = true) }`. */
    public fun setLimits(change: (Limits) -> Limits) {
        queue.sync {
            if (closed) return@sync
            start()
            // The app calls this after the user answered a permission dialog.
            sensors.refresh()
            call { core.setLimits(clock.now(), change(core.limits())) }
        }
    }

    /** One element each time the gateway wants a position. Answer with [setPosition]. */
    public val positionRequests: SharedFlow<Unit>
        get() = positionFlow.asSharedFlow()

    /**
     * The servers that answered a message of this phone in the last 7 days, newest first.
     * `Limits.exactServers` can hold these names. Do not write them to a log.
     */
    public val carriedServers: List<String>
        get() = queue.sync { core.carriedServers(clock.now()) }

    /**
     * Position from the app, or `null` if it has none. The gateway uses it only if the limits
     * allow location, and it drops a position that is older than 30 s.
     */
    public fun setPosition(position: Position?) {
        queue.post { if (started) send(Event.Position(position)) }
    }

    /** Deletes all stored messages and names of servers. The limits stay. */
    public fun erase() {
        queue.sync {
            if (!closed) call { core.erase(clock.now()) }
        }
    }

    /**
     * Sends stored messages now, for a background task of the app. Returns when the gateway has no
     * open work, at the latest after `within`. `true`: no stored uplink is left.
     */
    public suspend fun deliverStored(within: Duration): Boolean =
        suspendCancellableCoroutine { continuation ->
            val accepted = queue.post {
                if (closed) {
                    continuation.resume(false)
                    return@post
                }
                val ms = within.inWholeMilliseconds.coerceIn(0, MAX_DELIVERY_MS)
                val delivery = Delivery(now() + ms) { continuation.resume(it) }
                delivery.cancel = queue.schedule(ms) { finish(delivery) }
                deliveries.add(delivery)
                continuation.invokeOnCancellation {
                    queue.post {
                        if (deliveries.remove(delivery)) {
                            delivery.cancel()
                            sendPhone()
                        }
                    }
                }
                start()
                // Not idle before the core saw the budget and the time.
                idle = false
                sendPhone()
                send(Event.Tick)
            }
            if (!accepted) continuation.resume(false)
        }

    /** Stops the gateway and releases the platform. The stored state and limits stay. */
    @CourierPlatformApi
    public fun close() {
        if (closing.getAndSet(true)) return
        queue.sync {
            if (started) {
                // The core ends sessions, stops the scan and saves.
                phone?.let {
                    phone = it.copy(
                        bluetooth = BluetoothState.OFF,
                        app = AppState.BACKGROUND,
                    )
                    sendPhone()
                }
                sensors.stop()
            }
            closed = true
            cancelTimer?.invoke()
            deliveries.toList().forEach(::finish)
            transport.close()
        }
        queue.shutdown()
    }

    private fun now(): Long = clock.now().monoMs.toLong()

    private fun start() {
        if (started || closed) return
        started = true
        radio.start { send(it) }
        sensors.start(
            onState = { state -> onQueue { phone = state; sendPhone() } },
            onNetworkChange = { onQueue { transport.networkChanged() } },
        )
    }

    private fun onQueue(task: () -> Unit) {
        if (queue.isCurrent) task() else queue.post(task)
    }

    private fun sendPhone() {
        val state = phone ?: return
        val deadline = deliveries.maxOfOrNull { it.deadlineMs }
        val left = if (state.app == AppState.BACKGROUND && deadline != null) {
            (deadline - now()).coerceAtLeast(0).toUInt()
        } else {
            null
        }
        val next = state.copy(runTimeLeftMs = left)
        if (next == sent) return
        sent = next
        send(Event.Phone(next))
    }

    private fun send(event: Event) {
        if (!closed) call { core.handle(clock.now(), event) }
    }

    /**
     * Runs one call of the core and all its actions before the next call. An action can report an
     * event at once. That event waits here (docs/design.md, Section 3.10, rule 2).
     */
    private fun call(step: () -> Step) {
        check(queue.isCurrent) { "a call into the core outside of the queue" }
        calls.add(step)
        if (running) return
        running = true
        try {
            while (calls.isNotEmpty()) execute(calls.removeFirst()())
        } finally {
            running = false
        }
        if (idle) deliveries.toList().forEach(::finish)
    }

    private fun execute(step: Step) {
        // After a failed save the file has neither the message of an ACK, nor the connection and the
        // request that the limits count.
        var saved = true
        val notSent = mutableListOf<ULong>()
        for (action in step.actions) {
            when (action) {
                is Action.Save -> try {
                    store.write(action.state)
                } catch (_: java.io.IOException) {
                    saved = false
                }
                is Action.Scan -> radio.scan(action.plan)
                is Action.Connect -> if (saved)
                    radio.connect(action.peer, action.serviceUuid, action.characteristicUuid)
                is Action.Write -> if (saved) radio.write(action.peer, action.frame)
                is Action.Disconnect -> radio.disconnect(action.peer)
                is Action.Http -> if (saved) {
                    transport.exchange(action.request) { result, received ->
                        queue.post { send(Event.Http(action.id, result, received)) }
                    }
                } else {
                    notSent += action.id
                }
                is Action.RequestPosition -> positionFlow.tryEmit(Unit)
            }
        }
        if (!saved) {
            for (id in notSent.asReversed()) {
                calls.addFirst { core.handle(clock.now(), Event.Http(id, HttpResult.Offline, 0u)) }
            }
            calls.addFirst { core.handle(clock.now(), Event.SaveFailed) }
        }
        cancelTimer?.invoke()
        cancelTimer = step.wakeAtMonoMs?.let { at ->
            queue.schedule((at.toLong() - now()).coerceAtLeast(0)) { send(Event.Tick) }
        }
        idle = step.idle
        if (step.statusChanged) statusFlow.value = readStatus()
    }

    private fun readStatus(): Status {
        val status = core.status(clock.now())
        if (status.state == RunState.FAULT && !faultHandled) {
            faultHandled = true
            // The next step has the actions that stop the scan and the connections.
            queue.post { send(Event.Tick) }
        }
        return status
    }

    private fun finish(delivery: Delivery) {
        if (!deliveries.remove(delivery)) return
        delivery.cancel()
        delivery.done(readStatus().storedUplinks == 0u)
        // Without a delivery there is no budget.
        sendPhone()
    }

    private companion object {
        const val MAX_DELIVERY_MS = 10 * 60 * 1000L
    }
}

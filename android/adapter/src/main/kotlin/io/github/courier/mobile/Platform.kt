package io.github.courier.mobile

import io.github.courier.mobile.core.Action
import io.github.courier.mobile.core.Event
import io.github.courier.mobile.core.GatewayCore
import io.github.courier.mobile.core.GatewayCoreInterface
import io.github.courier.mobile.core.HttpRequest
import io.github.courier.mobile.core.HttpResult
import io.github.courier.mobile.core.Options
import io.github.courier.mobile.core.PhoneState
import io.github.courier.mobile.core.ScanPlan
import io.github.courier.mobile.core.Timestamp
import java.util.concurrent.ExecutionException
import java.util.concurrent.FutureTask

/** Marks the interfaces between the plain module and the classes of a platform. */
@RequiresOptIn(message = "Only for the platform classes of courier-mobile and their tests.")
@Retention(AnnotationRetention.BINARY)
public annotation class CourierPlatformApi

/** One serial queue. Every call into the core comes from it. */
@CourierPlatformApi
public interface SerialQueue {
    public val isCurrent: Boolean

    /** `false`: the queue is shut down and drops the task. */
    public fun post(task: () -> Unit): Boolean

    /** Runs `task` on the queue after `delayMs`. The result cancels the task. */
    public fun schedule(delayMs: Long, task: () -> Unit): () -> Unit

    public fun shutdown()
}

/** Runs `block` on the queue and waits for its result. */
@CourierPlatformApi
public fun <T> SerialQueue.sync(block: () -> T): T {
    if (isCurrent) return block()
    val task = FutureTask(block)
    check(post(task::run)) { "the gateway is closed" }
    try {
        return task.get()
    } catch (e: ExecutionException) {
        throw e.cause ?: e
    }
}

/** Both clocks of the phone. `monoMs` also counts while the phone sleeps. */
@CourierPlatformApi
public fun interface Clock {
    public fun now(): Timestamp
}

/**
 * Bluetooth. All functions are called on the queue, and `report` must be called on the queue.
 * For [Event.Discovered] the call of `report` must happen while the radio still holds the
 * platform object of the peer: the engine can call [connect] inside `report`.
 */
@CourierPlatformApi
public interface Radio {
    public fun start(report: (Event) -> Unit)

    /** Starts or replaces the scan. `null` stops it. */
    public fun scan(plan: ScanPlan?)

    public fun connect(peer: String, serviceUuid: String, characteristicUuid: String)

    /** Sends one frame with Write Without Response, see [Action.Write]. */
    public fun write(peer: String, frame: ByteArray)

    public fun disconnect(peer: String)
}

/** HTTPS. */
@CourierPlatformApi
public interface Transport {
    /**
     * One exchange. `done` is called once, on any thread, with the bytes that all connections of
     * the exchange received, with TLS.
     */
    public fun exchange(request: HttpRequest, done: (HttpResult, ULong) -> Unit)

    /** Connections and TLS sessions of the old network must not be used again. */
    public fun networkChanged()

    public fun close()
}

/** The state file. */
@CourierPlatformApi
public interface Store {
    /** `null` if there is no file or it cannot be read. */
    public fun read(): ByteArray?

    /** Replaces the file atomically. An empty `state` deletes it. */
    public fun write(state: ByteArray)
}

/** State of the phone. */
@CourierPlatformApi
public interface Sensors {
    /**
     * Calls `onState` once before it returns, and after every change. `runTimeLeftMs` is always
     * `null`: the engine sets it. `onNetworkChange` reports another network. Both can come from
     * any thread.
     */
    public fun start(onState: (PhoneState) -> Unit, onNetworkChange: () -> Unit)

    /** Reads the state again. A new permission has no event of its own. */
    public fun refresh()

    public fun stop()
}

/** The platform of one gateway. */
@CourierPlatformApi
public class PlatformParts(
    public val queue: SerialQueue,
    public val clock: Clock,
    public val radio: Radio,
    public val transport: Transport,
    public val store: Store,
    public val sensors: Sensors,
    /** Creates the core. The tests use another one. */
    public val makeCore: (Options, ByteArray?, Timestamp) -> GatewayCoreInterface = ::GatewayCore,
)

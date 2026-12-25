@file:OptIn(CourierPlatformApi::class)

package io.github.courier.mobile

import android.content.Context
import android.os.Handler
import android.os.HandlerThread
import android.os.SystemClock
import io.github.courier.mobile.core.Timestamp
import java.io.File

/**
 * Creates the gateway of an app. Call it in `Application.onCreate`: it counts the started
 * activities from this moment. Make one object per process.
 */
public fun CourierGateway(
    context: Context,
    configuration: Configuration = Configuration(),
): CourierGateway {
    val app = context.applicationContext
    val thread = HandlerThread("courier-gateway").apply { start() }
    val handler = Handler(thread.looper)
    val queue = HandlerQueue(handler)
    val clock = Clock {
        Timestamp(
            SystemClock.elapsedRealtime().toULong(),
            (System.currentTimeMillis() / 1000).toULong(),
        )
    }
    val sensors = AndroidSensors(app, handler, queue)
    return CourierGateway(
        configuration,
        PlatformParts(
            queue,
            clock,
            AndroidRadio(app, handler, queue),
            OkHttpTransport(configuration, sensors::online),
            FileStore(File(app.noBackupFilesDir, "courier")),
            sensors,
        ),
    )
}

internal class HandlerQueue(private val handler: Handler) : SerialQueue {
    override val isCurrent: Boolean
        get() = handler.looper.isCurrentThread

    override fun post(task: () -> Unit): Boolean = handler.post(task)

    // The delay does not count while the phone sleeps. The next event then finds the passed time.
    override fun schedule(delayMs: Long, task: () -> Unit): () -> Unit {
        val runnable = Runnable(task)
        handler.postDelayed(runnable, delayMs)
        return { handler.removeCallbacks(runnable) }
    }

    override fun shutdown() {
        handler.looper.quitSafely()
    }
}

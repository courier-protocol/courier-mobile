@file:OptIn(CourierPlatformApi::class)

package io.github.courier.mobile

import io.github.courier.mobile.core.ScanPlan

/**
 * Starts and stops the scan within the limits of Android (docs/design.md, Section 4.1): at most 5
 * starts in 30 s, and no scan that runs for 30 min. Both limits are reports, not documentation.
 */
@CourierPlatformApi
public class ScanSchedule(
    private val queue: SerialQueue,
    private val monoMs: () -> Long,
    private val start: (ScanPlan) -> Boolean,
    private val stop: () -> Unit,
) {
    private var plan: ScanPlan? = null
    private var scanning = false
    private var cancel: () -> Unit = {}
    private val starts = ArrayDeque<Long>()

    public fun set(plan: ScanPlan?) {
        if (plan == this.plan) return
        halt()
        this.plan = plan
        run()
    }

    /** The platform ended the scan with an error. */
    public fun failed() {
        halt()
        if (plan != null) cancel = queue.schedule(WINDOW_MS) { run() }
    }

    private fun halt() {
        cancel()
        cancel = {}
        if (scanning) stop()
        scanning = false
    }

    private fun run() {
        val plan = plan ?: return
        val now = monoMs()
        while (starts.isNotEmpty() && now - starts.first() >= WINDOW_MS) starts.removeFirst()
        if (starts.size >= STARTS_MAX) {
            cancel = queue.schedule(starts.first() + WINDOW_MS - now) { run() }
            return
        }
        starts.add(now)
        scanning = start(plan)
        cancel = queue.schedule(if (scanning) RENEW_MS else WINDOW_MS) {
            halt()
            run()
        }
    }

    private companion object {
        const val STARTS_MAX = 5
        const val WINDOW_MS = 30_000L
        const val RENEW_MS = 25 * 60_000L
    }
}

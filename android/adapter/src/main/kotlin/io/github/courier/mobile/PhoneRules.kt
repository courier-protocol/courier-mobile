@file:OptIn(CourierPlatformApi::class)

package io.github.courier.mobile

import io.github.courier.mobile.core.AppState
import io.github.courier.mobile.core.NetworkState

/** The network state from what `ConnectivityManager` tells about the default network. */
@CourierPlatformApi
public fun networkState(internet: Boolean, notMetered: Boolean, dataSaver: Boolean): NetworkState =
    when {
        !internet -> NetworkState.OFFLINE
        !notMetered || dataSaver -> NetworkState.METERED
        else -> NetworkState.UNMETERED
    }

/**
 * Foreground or background, from the number of started activities. A change of the configuration
 * stops one activity and starts the next one, so the background counts only after a delay.
 */
@CourierPlatformApi
public class ForegroundTracker(
    private val queue: SerialQueue,
    private val changed: (AppState) -> Unit,
) {
    private var activities = 0
    private var cancel: () -> Unit = {}

    public var state: AppState = AppState.BACKGROUND
        private set

    public fun activityStarted() {
        activities++
        cancel()
        set(AppState.FOREGROUND)
    }

    public fun activityStopped() {
        activities = (activities - 1).coerceAtLeast(0)
        cancel()
        if (activities == 0) cancel = queue.schedule(DELAY_MS) { set(AppState.BACKGROUND) }
    }

    private fun set(next: AppState) {
        if (next == state) return
        state = next
        changed(next)
    }

    private companion object {
        const val DELAY_MS = 700L
    }
}

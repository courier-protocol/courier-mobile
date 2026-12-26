@file:OptIn(CourierPlatformApi::class)

package io.github.courier.mobile

import io.github.courier.mobile.core.AppState
import io.github.courier.mobile.core.BluetoothState
import io.github.courier.mobile.core.NetworkState

/** The network state from what `ConnectivityManager` tells about the default network. */
@CourierPlatformApi
public fun networkState(internet: Boolean, notMetered: Boolean, dataSaver: Boolean): NetworkState =
    when {
        !internet -> NetworkState.OFFLINE
        !notMetered || dataSaver -> NetworkState.METERED
        else -> NetworkState.UNMETERED
    }

/** What the manifest of the app says about a permission, and what the user decided. */
@CourierPlatformApi
public data class Permission(
    val declared: Boolean,
    val granted: Boolean = false,
    /** `android:usesPermissionFlags="neverForLocation"` */
    val neverForLocation: Boolean = false,
)

/**
 * The state of Bluetooth. `sdk` is the API level of the phone.
 *
 * The system gives an app no scan results, and no error, without `ACCESS_FINE_LOCATION`. From
 * Android 12 (API 31) on the flag `neverForLocation` replaces this permission.
 */
@CourierPlatformApi
public fun bluetoothState(
    sdk: Int,
    supported: Boolean,
    enabled: Boolean,
    scan: Permission,
    connect: Permission,
    fineLocation: Permission,
): BluetoothState {
    val android12 = sdk >= 31
    val location = if (android12 && scan.neverForLocation) emptyList() else listOf(fineLocation)
    val needed = location + if (android12) listOf(scan, connect) else emptyList()
    return when {
        !supported -> BluetoothState.UNSUPPORTED
        needed.any { !it.declared } -> BluetoothState.NOT_DECLARED
        needed.any { !it.granted } -> BluetoothState.DENIED
        enabled -> BluetoothState.READY
        else -> BluetoothState.OFF
    }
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

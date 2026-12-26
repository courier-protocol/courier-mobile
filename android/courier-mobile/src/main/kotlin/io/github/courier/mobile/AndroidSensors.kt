@file:OptIn(CourierPlatformApi::class)

package io.github.courier.mobile

import android.Manifest
import android.app.Activity
import android.app.Application
import android.bluetooth.BluetoothAdapter
import android.bluetooth.BluetoothManager
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.net.ConnectivityManager
import android.net.Network
import android.net.NetworkCapabilities
import android.os.BatteryManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.PowerManager
import io.github.courier.mobile.core.BluetoothState
import io.github.courier.mobile.core.NetworkState
import io.github.courier.mobile.core.PhoneState

/** Reads Bluetooth, network, battery, power saving and the state of the app. */
internal class AndroidSensors(
    private val context: Context,
    private val handler: Handler,
    private val queue: SerialQueue,
) : Sensors {
    private var onState: ((PhoneState) -> Unit)? = null
    private var onNetworkChange: () -> Unit = {}
    private var network: Network? = null
    private val connectivity = context.getSystemService(ConnectivityManager::class.java)
    private val power = context.getSystemService(PowerManager::class.java)
    private val tracker = ForegroundTracker(queue) { refresh() }

    init {
        // From the creation on, so no start of an activity is missed.
        (context as? Application)?.registerActivityLifecycleCallbacks(object :
            Application.ActivityLifecycleCallbacks {
            override fun onActivityStarted(activity: Activity) {
                queue.post { tracker.activityStarted() }
            }

            override fun onActivityStopped(activity: Activity) {
                queue.post { tracker.activityStopped() }
            }

            override fun onActivityCreated(activity: Activity, state: Bundle?) {}
            override fun onActivityResumed(activity: Activity) {}
            override fun onActivityPaused(activity: Activity) {}
            override fun onActivitySaveInstanceState(activity: Activity, state: Bundle) {}
            override fun onActivityDestroyed(activity: Activity) {}
        })
    }

    private val receiver = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) = refresh()
    }

    private val networks = object : ConnectivityManager.NetworkCallback() {
        override fun onCapabilitiesChanged(changed: Network, capabilities: NetworkCapabilities) {
            if (network != changed) {
                network = changed
                onNetworkChange()
            }
            report(capabilities)
        }

        override fun onLost(lost: Network) {
            network = null
            onNetworkChange()
            report(null)
        }
    }

    override fun start(onState: (PhoneState) -> Unit, onNetworkChange: () -> Unit) {
        this.onState = onState
        this.onNetworkChange = onNetworkChange
        network = connectivity.activeNetwork
        refresh()
        val filter = IntentFilter().apply {
            addAction(BluetoothAdapter.ACTION_STATE_CHANGED)
            addAction(Intent.ACTION_BATTERY_CHANGED)
            addAction(PowerManager.ACTION_POWER_SAVE_MODE_CHANGED)
            addAction(ConnectivityManager.ACTION_RESTRICT_BACKGROUND_CHANGED)
        }
        // Only broadcasts of the system.
        context.registerReceiver(receiver, filter, null, handler)
        connectivity.registerDefaultNetworkCallback(networks, handler)
    }

    override fun refresh() {
        report(connectivity.activeNetwork?.let(connectivity::getNetworkCapabilities))
    }

    override fun stop() {
        onState = null
        context.unregisterReceiver(receiver)
        connectivity.unregisterNetworkCallback(networks)
    }

    fun online(): Boolean = connectivity.activeNetwork != null

    private fun report(capabilities: NetworkCapabilities?) {
        val report = onState ?: return
        // A sticky broadcast: the call returns the last one.
        val battery = context.registerReceiver(null, IntentFilter(Intent.ACTION_BATTERY_CHANGED))
        val level = battery?.getIntExtra(BatteryManager.EXTRA_LEVEL, -1) ?: -1
        val scale = battery?.getIntExtra(BatteryManager.EXTRA_SCALE, -1) ?: -1
        val percent = if (level >= 0 && scale > 0) (level * 100 / scale).coerceAtMost(100) else null
        report(
            PhoneState(
                bluetooth(),
                network(capabilities),
                percent?.toUByte(),
                (battery?.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) ?: 0) != 0,
                power.isPowerSaveMode,
                tracker.state,
                null,
            ),
        )
    }

    private fun network(capabilities: NetworkCapabilities?): NetworkState = networkState(
        capabilities?.hasCapability(NetworkCapabilities.NET_CAPABILITY_INTERNET) == true,
        capabilities?.hasCapability(NetworkCapabilities.NET_CAPABILITY_NOT_METERED) == true,
        connectivity.restrictBackgroundStatus ==
            ConnectivityManager.RESTRICT_BACKGROUND_STATUS_ENABLED,
    )

    private fun bluetooth(): BluetoothState {
        val adapter = context.getSystemService(BluetoothManager::class.java)?.adapter
        val le = context.packageManager.hasSystemFeature(PackageManager.FEATURE_BLUETOOTH_LE)
        return bluetoothState(
            Build.VERSION.SDK_INT,
            adapter != null && le,
            adapter?.isEnabled == true,
            permission(Manifest.permission.BLUETOOTH_SCAN),
            permission(Manifest.permission.BLUETOOTH_CONNECT),
            permission(Manifest.permission.ACCESS_FINE_LOCATION),
        )
    }

    /** The permissions in the merged manifest, with their flags. */
    private val declared: Map<String, Int> by lazy {
        val info = context.packageManager
            .getPackageInfo(context.packageName, PackageManager.GET_PERMISSIONS)
        val flags = info.requestedPermissionsFlags
        info.requestedPermissions.orEmpty().withIndex()
            .associate { (i, name) -> name to (flags?.getOrNull(i) ?: 0) }
    }

    private fun permission(name: String): Permission {
        val flags = declared[name]
        return Permission(
            flags != null,
            context.checkSelfPermission(name) == PackageManager.PERMISSION_GRANTED,
            // Older versions of Android do not have this flag.
            (flags ?: 0) and PackageInfo.REQUESTED_PERMISSION_NEVER_FOR_LOCATION != 0,
        )
    }
}

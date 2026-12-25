@file:OptIn(CourierPlatformApi::class)
// The core asks for Bluetooth work only while the sensors report the permissions. A permission
// that the user removes later ends the process. The catches of SecurityException cover the rest.
@file:SuppressLint("MissingPermission")

package io.github.courier.mobile

import android.annotation.SuppressLint
import android.bluetooth.BluetoothDevice
import android.bluetooth.BluetoothGatt
import android.bluetooth.BluetoothGattCallback
import android.bluetooth.BluetoothGattCharacteristic
import android.bluetooth.BluetoothGattDescriptor
import android.bluetooth.BluetoothManager
import android.bluetooth.BluetoothProfile
import android.bluetooth.BluetoothStatusCodes
import android.bluetooth.le.ScanCallback
import android.bluetooth.le.ScanFilter
import android.bluetooth.le.ScanResult
import android.bluetooth.le.ScanSettings
import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.ParcelUuid
import android.os.SystemClock
import io.github.courier.mobile.core.Event
import io.github.courier.mobile.core.ScanPlan
import io.github.courier.mobile.core.ServiceData
import java.util.UUID

/** Bluetooth of Android. It only moves values between the platform and the plain classes. */
internal class AndroidRadio(
    private val context: Context,
    private val handler: Handler,
    private val queue: SerialQueue,
) : Radio {
    private val adapter = context.getSystemService(BluetoothManager::class.java)?.adapter
    private var report: (Event) -> Unit = {}
    private val links = Links(queue, { report(it) }, ::open)
    private val schedule = ScanSchedule(queue, SystemClock::elapsedRealtime, ::startScan, ::stopScan)

    // The device of the discovery that the engine handles now.
    private var seen: BluetoothDevice? = null

    override fun start(report: (Event) -> Unit) {
        this.report = report
    }

    override fun scan(plan: ScanPlan?) = schedule.set(plan)

    override fun connect(peer: String, serviceUuid: String, characteristicUuid: String) =
        links.connect(peer, serviceUuid, characteristicUuid)

    override fun write(peer: String, frame: ByteArray) = links.write(peer, frame)

    override fun disconnect(peer: String) = links.disconnect(peer)

    private val callback = object : ScanCallback() {
        override fun onScanResult(callbackType: Int, result: ScanResult) {
            queue.post { discovered(result) }
        }

        override fun onScanFailed(errorCode: Int) {
            queue.post { schedule.failed() }
        }
    }

    private fun startScan(plan: ScanPlan): Boolean {
        val scanner = adapter?.bluetoothLeScanner ?: return false
        val filters = plan.serviceUuids.map {
            ScanFilter.Builder().setServiceUuid(ParcelUuid(UUID.fromString(it))).build()
        } + plan.serviceDataUuids.map {
            // Any data of this UUID.
            ScanFilter.Builder()
                .setServiceData(ParcelUuid(UUID.fromString(it)), ByteArray(0))
                .build()
        }
        // Android reports every advertisement with these settings, as `duplicates` asks.
        val settings = ScanSettings.Builder()
            .setScanMode(ScanSettings.SCAN_MODE_BALANCED)
            .build()
        return try {
            scanner.startScan(filters, settings, callback)
            true
        } catch (_: SecurityException) {
            false
        } catch (_: IllegalStateException) {
            false
        }
    }

    private fun stopScan() {
        try {
            adapter?.bluetoothLeScanner?.stopScan(callback)
        } catch (_: SecurityException) {
        } catch (_: IllegalStateException) {
            // Bluetooth is off. The scan ended with it.
        }
    }

    private fun discovered(result: ScanResult) {
        val record = result.scanRecord ?: return
        val data = record.serviceData.orEmpty().map { ServiceData(it.key.uuid.toString(), it.value) }
        seen = result.device
        report(
            Event.Discovered(
                result.device.address,
                record.serviceUuids.orEmpty().map { it.uuid.toString() },
                data,
                result.rssi.toShort(),
                result.isConnectable,
            ),
        )
        seen = null
    }

    private fun open(link: GattLink): GattPort? {
        // Only the object of the scan result has the type of the address.
        val device = seen?.takeIf { it.address == link.peer } ?: return null
        val port = AndroidGatt(link)
        return try {
            port.gatt = device.connectGatt(
                context,
                false,
                port,
                BluetoothDevice.TRANSPORT_LE,
                BluetoothDevice.PHY_LE_1M_MASK,
                handler,
            ) ?: return null
            port
        } catch (_: SecurityException) {
            null
        }
    }
}

/** One `BluetoothGatt`. Its callbacks come on the queue, because `connectGatt` got its handler. */
internal class AndroidGatt(private val link: GattLink) : BluetoothGattCallback(), GattPort {
    var gatt: BluetoothGatt? = null
    private var characteristic: BluetoothGattCharacteristic? = null
    private var closed = false

    override fun requestMtu(mtu: Int): Boolean = guarded { gatt?.requestMtu(mtu) == true }

    override fun discoverServices(): Boolean = guarded { gatt?.discoverServices() == true }

    override fun enableNotifications(serviceUuid: String, characteristicUuid: String): Boolean =
        guarded {
            val gatt = gatt
            val found = gatt?.getService(UUID.fromString(serviceUuid))
                ?.getCharacteristic(UUID.fromString(characteristicUuid))
            val descriptor = found?.getDescriptor(CLIENT_CONFIGURATION)
            if (gatt == null || found == null || descriptor == null ||
                !gatt.setCharacteristicNotification(found, true)
            ) {
                false
            } else {
                characteristic = found
                writeDescriptor(gatt, descriptor, BluetoothGattDescriptor.ENABLE_NOTIFICATION_VALUE)
            }
        }

    override fun write(frame: ByteArray): Boolean = guarded {
        val gatt = gatt
        val target = characteristic
        val type = BluetoothGattCharacteristic.WRITE_TYPE_NO_RESPONSE
        if (gatt == null || target == null) {
            false
        } else if (Build.VERSION.SDK_INT >= 33) {
            gatt.writeCharacteristic(target, frame, type) == BluetoothStatusCodes.SUCCESS
        } else {
            @Suppress("DEPRECATION")
            run {
                target.writeType = type
                target.value = frame
                gatt.writeCharacteristic(target)
            }
        }
    }

    override fun close() {
        closed = true
        guarded {
            gatt?.disconnect()
            gatt?.close()
            true
        }
        gatt = null
    }

    private fun writeDescriptor(
        gatt: BluetoothGatt,
        descriptor: BluetoothGattDescriptor,
        value: ByteArray,
    ): Boolean = if (Build.VERSION.SDK_INT >= 33) {
        gatt.writeDescriptor(descriptor, value) == BluetoothStatusCodes.SUCCESS
    } else {
        @Suppress("DEPRECATION")
        run {
            descriptor.value = value
            gatt.writeDescriptor(descriptor)
        }
    }

    private inline fun guarded(operation: () -> Boolean): Boolean = try {
        operation()
    } catch (_: SecurityException) {
        false
    }

    override fun onConnectionStateChange(gatt: BluetoothGatt, status: Int, newState: Int) {
        if (closed) return
        if (status == BluetoothGatt.GATT_SUCCESS && newState == BluetoothProfile.STATE_CONNECTED) {
            link.onConnected()
        } else if (status != BluetoothGatt.GATT_SUCCESS ||
            newState == BluetoothProfile.STATE_DISCONNECTED
        ) {
            link.onDisconnected()
        }
    }

    override fun onMtuChanged(gatt: BluetoothGatt, mtu: Int, status: Int) {
        if (!closed) link.onMtu(mtu.takeIf { status == BluetoothGatt.GATT_SUCCESS })
    }

    override fun onServicesDiscovered(gatt: BluetoothGatt, status: Int) {
        if (!closed) link.onServices(status == BluetoothGatt.GATT_SUCCESS)
    }

    override fun onDescriptorWrite(
        gatt: BluetoothGatt,
        descriptor: BluetoothGattDescriptor,
        status: Int,
    ) {
        if (!closed) link.onNotificationsEnabled(status == BluetoothGatt.GATT_SUCCESS)
    }

    override fun onCharacteristicWrite(
        gatt: BluetoothGatt,
        characteristic: BluetoothGattCharacteristic,
        status: Int,
    ) {
        if (!closed) link.onWritten(status == BluetoothGatt.GATT_SUCCESS)
    }

    // Android 13 and later call this form.
    override fun onCharacteristicChanged(
        gatt: BluetoothGatt,
        characteristic: BluetoothGattCharacteristic,
        value: ByteArray,
    ) {
        if (!closed) link.onNotification(value.copyOf())
    }

    @Deprecated("Android 12 and earlier call this form")
    override fun onCharacteristicChanged(
        gatt: BluetoothGatt,
        characteristic: BluetoothGattCharacteristic,
    ) {
        if (closed || Build.VERSION.SDK_INT >= 33) return
        @Suppress("DEPRECATION")
        characteristic.value?.let { link.onNotification(it.copyOf()) }
    }

    private companion object {
        /** Client Characteristic Configuration of the Bluetooth specification. */
        val CLIENT_CONFIGURATION: UUID = UUID.fromString("00002902-0000-1000-8000-00805f9b34fb")
    }
}

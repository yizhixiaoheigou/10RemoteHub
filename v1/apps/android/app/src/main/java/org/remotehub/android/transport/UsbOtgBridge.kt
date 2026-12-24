package org.remotehub.android.transport

import android.hardware.usb.UsbConstants
import android.hardware.usb.UsbDevice
import android.hardware.usb.UsbDeviceConnection
import android.hardware.usb.UsbEndpoint
import android.hardware.usb.UsbInterface
import android.hardware.usb.UsbManager
import android.util.Log
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import org.remotehub.android.core.CoreFrameOutput
import org.remotehub.android.core.KeyEdge
import org.remotehub.android.core.LocalMobileCoreBridge
import org.remotehub.android.core.MobileCoreBridge
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Non-Root Android USB OTG collector using standard `UsbManager`.
 *
 * Claims `0416:0602` key interfaces (1 & 4) independently from voice interface (3):
 * - Voice interface issues never block key reading (including `#` = `hid:7:204`).
 * - Kernel HID driver is detached via `claimInterface(intf, true)` so original keys never leak.
 */
class UsbOtgBridge(
    private val usbManager: UsbManager,
    private val core: MobileCoreBridge,
    private val scope: CoroutineScope,
    private val onKey: (KeyEdge) -> Unit,
    private val onVoiceFrame: (CoreFrameOutput) -> Unit,
    private val onHealthChanged: (keysReady: Boolean, voiceReady: Boolean) -> Unit,
    private val onDetached: (() -> Unit)? = null,
) {
    companion object {
        const val VENDOR_0416 = 0x0416
        const val PRODUCT_0602 = 0x0602
        const val PRODUCT_0601 = 0x0601
        const val VOICE_INTERFACE = 3
        val KEY_INTERFACES = intArrayOf(1, 4)
        val KEY_INTERFACES_0601 = intArrayOf(0, 1, 4)
        const val READ_EP_VOICE = 0x84
        const val WRITE_EP_VOICE = 0x05

        fun isUsb0416Receiver(vendorId: Int, productId: Int): Boolean =
            vendorId == VENDOR_0416 && (productId == PRODUCT_0602 || productId == PRODUCT_0601)
    }

    private val stateLock = Any()
    private var conn: UsbDeviceConnection? = null
    private var attachedDevice: UsbDevice? = null
    private val claimed = mutableListOf<UsbInterface>()
    private val jobs = mutableListOf<Job>()
    private val detachedNotified = AtomicBoolean(false)
    private val fallbackCore = LocalMobileCoreBridge()

    fun attachedDeviceId(): Int? = synchronized(stateLock) { attachedDevice?.deviceId }

    fun attach(device: UsbDevice): Boolean {
        detach()
        if (!usbManager.hasPermission(device)) {
            onHealthChanged(false, false)
            return false
        }
        val connection = usbManager.openDevice(device) ?: run {
            onHealthChanged(false, false)
            return false
        }
        synchronized(stateLock) {
            conn = connection
            attachedDevice = device
            detachedNotified.set(false)
        }

        var keysReady = false
        var voiceReady = false
        val is0416 = isUsb0416Receiver(device.vendorId, device.productId)
        val keyInterfaces = if (device.productId == PRODUCT_0601) KEY_INTERFACES_0601 else KEY_INTERFACES

        // 1. Claim key interfaces (decoupled from voice).
        // On 0416:0602 claim ONLY key interfaces 1 & 4 (avoid stealing air-mouse interface 2);
        // on 0416:0601 (XFRB303) claim key interfaces 0, 1 & 4.
        for (idx in 0 until device.interfaceCount) {
            val intf = device.getInterface(idx)
            val isTargetKey = is0416 && (intf.id in keyInterfaces)
            val isGenericHid = !is0416 && intf.interfaceClass == UsbConstants.USB_CLASS_HID

            if ((isTargetKey || isGenericHid) && connection.claimInterface(intf, true)) {
                claimed += intf
                val descriptor = ByteArray(1024)
                val len = connection.controlTransfer(
                    0x81, 6, 0x2200, intf.id, descriptor, descriptor.size, 1000
                )
                val usePrimary = if (len > 0) {
                    runCatching {
                        core.registerUsbHidDescriptor(intf.id, descriptor.copyOf(len))
                        true
                    }.getOrDefault(false)
                } else {
                    false
                }
                fallbackCore.registerUsbHidDescriptor(intf.id, if (len > 0) descriptor.copyOf(len) else byteArrayOf(0))
                val ep = findInterruptEndpoint(intf, UsbConstants.USB_DIR_IN)
                Log.i(
                    "10RemoteHub",
                    "usb attach intf=${intf.id} descLen=$len primary=$usePrimary ep=${ep?.address} maxPkt=${ep?.maxPacketSize}",
                )
                if (ep != null) {
                    keysReady = true
                    startKeyLoop(connection, intf.id, ep, usePrimary)
                }
            }
        }

        // 2. Independently claim 0416:0602 / 0416:0601 voice interface 3
        // Dynamically resolve IN/OUT endpoints so both XFDAG01_B (0x84/0x05) and
        // XFDA400_B / XFRB303 0416:0601 (0x82/0x03) work reliably.
        if (is0416) {
            runCatching { core.initUsb0416(device.productId) }
            for (idx in 0 until device.interfaceCount) {
                val intf = device.getInterface(idx)
                if (intf.id == VOICE_INTERFACE && connection.claimInterface(intf, true)) {
                    claimed += intf
                    val inEp = findEndpointByAddress(intf, READ_EP_VOICE)
                        ?: findInterruptEndpoint(intf, UsbConstants.USB_DIR_IN)
                    val outEp = findEndpointByAddress(intf, WRITE_EP_VOICE)
                        ?: findInterruptEndpoint(intf, UsbConstants.USB_DIR_OUT)
                    Log.i(
                        "10RemoteHub",
                        "usb voice attach pid=0x%04x intf=%d inEp=0x%02x outEp=0x%02x".format(
                            device.productId,
                            intf.id,
                            inEp?.address ?: 0,
                            outEp?.address ?: 0,
                        ),
                    )
                    if (inEp != null && outEp != null) {
                        val ready = core.usb0416ReadyFrame()
                        connection.bulkTransfer(outEp, ready, ready.size, 1000)
                        voiceReady = true
                        startVoiceLoop(connection, inEp, outEp)
                    }
                }
            }
        }

        onHealthChanged(keysReady, voiceReady)
        return keysReady || voiceReady
    }

    private fun notifyHardwareDetached() {
        if (detachedNotified.compareAndSet(false, true)) {
            detach()
            onDetached?.invoke()
        }
    }

    private fun startKeyLoop(
        connection: UsbDeviceConnection,
        ifaceNum: Int,
        ep: UsbEndpoint,
        usePrimaryCore: Boolean,
    ) {
        val job = scope.launch(Dispatchers.IO) {
            // CRITICAL: Use exact endpoint wMaxPacketSize (e.g. 8 bytes for boot keyboard)!
            // Requesting 64 bytes on an 8-byte interrupt IN endpoint causes Qualcomm xHCI to wait
            // for 8 full packets until timeout and drop EVERY 8-byte arrow/keyboard report!
            val packetSize = ep.maxPacketSize.coerceIn(1, 64)
            val buf = ByteArray(packetSize)
            var fastErrors = 0
            while (isActive) {
                val started = System.currentTimeMillis()
                val n = connection.bulkTransfer(ep, buf, packetSize, 200)
                val elapsed = System.currentTimeMillis() - started
                if (n > 0) {
                    fastErrors = 0
                    val report = buf.copyOf(n)
                    val primaryEdges = if (usePrimaryCore) {
                        runCatching { core.feedUsbKeyReport(ifaceNum, report) }.getOrDefault(emptyList())
                    } else {
                        emptyList()
                    }
                    val edges = primaryEdges.ifEmpty {
                        runCatching { fallbackCore.feedUsbKeyReport(ifaceNum, report) }.getOrDefault(emptyList())
                    }
                    if (edges.isNotEmpty()) {
                        Log.d("10RemoteHub", "usb key intf=$ifaceNum len=$n edges=$edges")
                        edges.forEach(onKey)
                    }
                } else if (n < 0 && elapsed < 15L) {
                    // Audit P1-8: immediate negative bulkTransfer means the USB device was unplugged
                    // or endpoint broke — back off instead of hot-spinning, and detach after 10 failures.
                    fastErrors += 1
                    if (fastErrors >= 10) {
                        Log.w("10RemoteHub", "usb key loop detached after $fastErrors fast errors on intf=$ifaceNum")
                        notifyHardwareDetached()
                        break
                    }
                    delay(25)
                } else {
                    fastErrors = 0
                }
            }
        }
        synchronized(stateLock) { jobs += job }
    }

    private fun startVoiceLoop(
        connection: UsbDeviceConnection,
        inEp: UsbEndpoint,
        outEp: UsbEndpoint,
    ) {
        val job = scope.launch(Dispatchers.IO) {
            val buf = ByteArray(64)
            var fastErrors = 0
            while (isActive) {
                val now = System.currentTimeMillis()
                val n = connection.bulkTransfer(inEp, buf, buf.size, 50)
                val elapsed = System.currentTimeMillis() - now
                val out = if (n > 0) {
                    fastErrors = 0
                    core.feedUsb0416Voice(buf.copyOf(n), now)
                } else {
                    if (n < 0 && elapsed < 10L) {
                        fastErrors += 1
                        if (fastErrors >= 12) {
                            Log.w("10RemoteHub", "usb voice loop detached after $fastErrors fast errors")
                            notifyHardwareDetached()
                            break
                        }
                    } else {
                        fastErrors = 0
                    }
                    core.tickUsb0416(now)
                }
                for (cmd in out.outboundCommands) {
                    connection.bulkTransfer(outEp, cmd, cmd.size, 500)
                }
                if (out.voiceEdge != null || out.pcm16k.isNotEmpty() || out.warnings.isNotEmpty()) {
                    onVoiceFrame(out)
                }
                if (n <= 0) delay(if (fastErrors > 0) 25 else 10)
            }
        }
        synchronized(stateLock) { jobs += job }
    }

    fun detach() {
        val jobsToCancel: List<Job>
        val intfsToRelease: List<UsbInterface>
        val connToClose: UsbDeviceConnection?
        synchronized(stateLock) {
            jobsToCancel = jobs.toList()
            jobs.clear()
            intfsToRelease = claimed.toList()
            claimed.clear()
            connToClose = conn
            conn = null
            attachedDevice = null
        }
        jobsToCancel.forEach { it.cancel() }
        // Audit P1-8: wait for active bulkTransfer reader jobs to exit before releasing interfaces
        // and closing the UsbDeviceConnection, off the caller thread so UI never stalls.
        if (connToClose != null) {
            Thread({
                runBlocking {
                    withTimeoutOrNull(450L) {
                        jobsToCancel.forEach { runCatching { it.join() } }
                    }
                }
                intfsToRelease.forEach { runCatching { connToClose.releaseInterface(it) } }
                runCatching { connToClose.close() }
            }, "10rh-usb-detach").apply {
                isDaemon = true
                start()
            }
        }
        onHealthChanged(false, false)
    }

    private fun findInterruptEndpoint(intf: UsbInterface, direction: Int): UsbEndpoint? =
        (0 until intf.endpointCount)
            .map { intf.getEndpoint(it) }
            .firstOrNull { it.direction == direction }

    private fun findEndpointByAddress(intf: UsbInterface, address: Int): UsbEndpoint? =
        (0 until intf.endpointCount)
            .map { intf.getEndpoint(it) }
            .firstOrNull { it.address == address }
}

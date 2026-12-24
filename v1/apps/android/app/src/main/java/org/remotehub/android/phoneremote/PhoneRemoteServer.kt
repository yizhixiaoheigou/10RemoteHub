package org.remotehub.android.phoneremote

import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.OutputStream
import java.net.Inet4Address
import java.net.InetSocketAddress
import java.net.NetworkInterface
import java.net.ServerSocket
import java.net.Socket
import java.net.SocketTimeoutException
import java.security.SecureRandom
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.abs
import kotlin.math.roundToInt

/**
 * Protocol v2 LAN phone-remote server for Android / Android TV targets.
 * Speaks the exact same WebSocket JSON protocol as `v1/crates/phone-remote` so the existing
 * "飞鼠遥控器" WeChat Mini-Program can scan the QR code and control Android phones & TVs directly.
 */
data class PhoneRemoteAppItem(
    val id: String,
    val name: String,
    val packageName: String,
)

data class PhoneRemoteClientInfo(
    val connId: Long,
    val clientKind: String,
    val peer: String,
    val connectedAtMs: Long,
    val authed: Boolean,
)

data class PhoneRemoteStatus(
    val running: Boolean = false,
    val hostIp: String = "",
    val allIps: List<String> = emptyList(),
    val port: Int = PhoneRemoteServer.DEFAULT_PORT,
    val token: String = "",
    val pairUri: String = "",
    val webConfigUrl: String = "",
    val clients: List<PhoneRemoteClientInfo> = emptyList(),
    val lastError: String? = null,
)

/**
 * Host abstraction executed sequentially on the server's input worker thread.
 * Implemented by [AndroidPhoneRemoteHost] in production and by a recording stub in JVM unit tests.
 */
interface PhoneRemoteHost {
    fun deviceName(): String
    fun appVersion(): String
    fun isInputAllowed(): Boolean
    fun isVoiceReady(): Boolean = false
    fun localIpv4s(): List<String> = detectLocalIpv4Addresses()

    fun moveCursor(dx: Int, dy: Int)
    fun clickCursor(button: String, clicks: Int)
    fun dragCursor(startX: Float, startY: Float, endX: Float, endY: Float)
    fun cursorPosition(): Pair<Float, Float>
    fun scrollWheel(dx: Int, dy: Int)

    fun handleKey(key: String, action: String)
    fun handleCombo(keys: List<String>)
    fun handleMedia(action: String)
    fun handleSemanticAction(name: String)
    fun handleCommonAction(name: String): Boolean
    fun handleWindowOp(op: String)
    fun commitText(text: String)

    fun clipboardGet(): String
    fun clipboardSet(text: String)

    fun listLaunchableApps(): List<PhoneRemoteAppItem>
    fun appIconPngBase64(appId: String): String?
    fun launchApp(appId: String): Result<Unit>

    fun loadModesJson(): String? = null
    fun saveModesJson(rawJson: String) {}

    fun onVoicePcmFinished(pcm16kMonoLe: ByteArray) {}

    fun isTelevisionMode(): Boolean = false

    // Optional LAN config backup / web console hooks (safe defaults for lightweight test stubs).
    fun exportConfigBackupJson(): String? = null
    fun importConfigBackupJson(rawJson: String, replace: Boolean): Result<String> =
        Result.failure(UnsupportedOperationException("当前设备未开启配置导入接口"))
    fun configStatusSummary(): Map<String, Any?> = linkedMapOf(
        "deviceName" to deviceName(),
        "appVersion" to appVersion(),
        "isTvMode" to isTelevisionMode(),
        "accessibilityEnabled" to isInputAllowed(),
        "remappingEnabled" to true,
        "cursorSpeedLevel" to 1,
        "activeRemoteId" to null,
        "remotes" to emptyList<Map<String, Any?>>(),
    )
    fun selectRemoteById(remoteId: String): Boolean = false
    fun setRemappingEnabledFromRemote(enabled: Boolean): Boolean = false

    // Full browser-based physical remote & live hardware key learning hooks (for TV / iPhone web console).
    fun webRemotesDetail(): Map<String, Any?> = configStatusSummary()
    fun remotePhotoBytes(remoteId: String): Pair<ByteArray, String>? = null
    fun webCreateRemote(
        name: String,
        transport: String,
        deviceName: String = "",
        deviceAddress: String = "",
    ): Result<Map<String, Any?>> =
        Result.failure(UnsupportedOperationException("当前设备不支持网页新建遥控器"))
    fun webRenameRemote(remoteId: String, name: String): Boolean = false
    fun webDeleteRemote(remoteId: String): Boolean = false
    fun webUploadRemotePhoto(remoteId: String, base64Data: String, mime: String): Result<Unit> =
        Result.failure(UnsupportedOperationException("当前设备不支持网页上传照片"))
    fun webStartKeyLearn(): Map<String, Any?> = mapOf("active" to false, "seq" to 0L, "key" to null)
    fun webStopKeyLearn() {}
    fun webPollKeyLearn(): Map<String, Any?> = mapOf("active" to false, "seq" to 0L, "key" to null)
    fun webSaveBinding(remoteId: String, bindingMap: Map<String, Any?>): Result<Map<String, Any?>> =
        Result.failure(UnsupportedOperationException("当前设备不支持网页保存按键"))
    fun webDeleteBinding(remoteId: String, bindingId: String): Boolean = false
    fun webSaveAppLayer(
        remoteId: String,
        packageName: String,
        appName: String,
        enabled: Boolean,
        passthrough: Boolean? = null,
        copyFromLayerId: String = "",
        overwrite: Boolean = false,
    ): Result<Map<String, Any?>> =
        Result.failure(UnsupportedOperationException("当前设备不支持网页保存应用层"))
    fun webDeleteAppLayer(remoteId: String, layerId: String): Boolean = false
    fun webSaveLayerOverride(
        remoteId: String,
        layerId: String,
        bindingId: String,
        slotId: String,
        specMap: Map<String, Any?>?,
    ): Boolean = false
    fun webEnableAccessibilityViaLocalAdb(): Map<String, Any?> = linkedMapOf(
        "ok" to false,
        "code" to "UNSUPPORTED",
        "message" to "当前设备不支持本机 ADB 一键开启无障碍",
    )
    fun setAutoStartOnBootFromRemote(enabled: Boolean): Boolean = false
}

fun detectLocalIpv4Addresses(): List<String> {
    val preferred = mutableListOf<String>()
    val others = mutableListOf<String>()
    runCatching {
        val interfaces = NetworkInterface.getNetworkInterfaces() ?: return emptyList()
        while (interfaces.hasMoreElements()) {
            val nif = interfaces.nextElement()
            if (!nif.isUp || nif.isLoopback || nif.isVirtual) continue
            val ifName = nif.name.lowercase()
            val isWifiOrEth = ifName.startsWith("wlan") || ifName.startsWith("eth") || ifName.startsWith("en")
            val addrs = nif.inetAddresses
            while (addrs.hasMoreElements()) {
                val addr = addrs.nextElement()
                if (addr is Inet4Address && !addr.isLoopbackAddress && !addr.isLinkLocalAddress) {
                    val host = addr.hostAddress ?: continue
                    if (isWifiOrEth) preferred.add(host) else others.add(host)
                }
            }
        }
    }
    return (preferred + others).distinct()
}

class PhoneRemoteServer(
    private val host: PhoneRemoteHost,
    private val bindHost: String = "0.0.0.0",
    private val preferredPort: Int = DEFAULT_PORT,
    initialToken: String? = null,
    private val onStatusChanged: ((PhoneRemoteStatus) -> Unit)? = null,
) {
    companion object {
        const val PROTOCOL_VERSION = 2
        const val PAIR_SCHEME = "squirrelremote"
        const val DEFAULT_PORT = 8765
        const val PORT_SCAN_END = 8775
        const val MAX_CLIENTS = 4
        const val MAX_CONCURRENT_HANDLERS = MAX_CLIENTS * 2
        const val HANDSHAKE_TIMEOUT_MS = 10_000L
        const val HEARTBEAT_IDLE_MS = 30_000L
        const val HEARTBEAT_PONG_TIMEOUT_MS = 15_000L
        const val MAX_TEXT_BYTES = 32 * 1024
        const val MAX_VOICE_BYTES = 16_000 * 2 * 60 // 60s @ 16kHz 16-bit mono (~1.92 MB)
        private const val AUTH_FAIL_DELAY_MS = 350L
        private const val ACCEPT_POLL_MS = 2_000
        private const val READ_POLL_MS = 2_000
        private const val WORKER_QUEUE_CAPACITY = 512

        private val DESKTOP_ONLY_ACTION_KINDS = setOf(
            "open_file",
            "file",
            "mac_shortcut",
            "close_window",
            "minimize_window",
            "quit_app",
        )

        private val DESKTOP_ONLY_COMMON_TARGETS = setOf(
            "finder_search",
            "space_left",
            "space_right",
            "win_desktop_left",
            "win_desktop_right",
            "toggle_dock",
            "dock",
            "menu_bar",
            "status_menu",
            "file_explorer",
            "system_search",
            "hide_current_app",
            "maximize_window",
            "snap_left",
            "snap_right",
            "next_tab",
            "previous_tab",
            "next_window",
            "previous_window",
            "previous_app",
            "app_overview",
            "previous_input",
            "next_input",
            "win_input_switch",
            "screenshot_region",
            "screenshot_full",
            "screenshot_region_clipboard",
            "screenshot_full_clipboard",
            "task_manager",
            "clipboard_history",
            "focus_next_window",
            "focus_toolbar",
            "focus_floating",
        )

        private val DESKTOP_ONLY_MODIFIER_KEYS = setOf(
            "cmd", "command", "meta", "super", "win", "ctrl", "control", "alt", "option",
            "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11", "f12",
        )

        /**
         * Detects whether a synced Mini-Program modes bundle contains desktop-only PC/Mac actions
         * (e.g. Finder search, Cmd/Ctrl shortcuts, window close/minimize) so an older Mini-Program
         * client switching from a computer to an Android phone/TV never pollutes Android storage.
         */
        fun containsDesktopOnlyActions(modesMap: Map<String, Any?>): Boolean {
            fun inspectComponents(rawComps: Any?): Boolean {
                val list = rawComps as? List<*> ?: return false
                for (compAny in list) {
                    val comp = compAny as? Map<*, *> ?: continue
                    val items = comp["items"] as? List<*> ?: continue
                    for (itemAny in items) {
                        val item = itemAny as? Map<*, *> ?: continue
                        val send = item["send"] as? Map<*, *> ?: continue
                        val kind = (send["kind"] as? String)?.lowercase().orEmpty()
                        if (kind in DESKTOP_ONLY_ACTION_KINDS) return true
                        if (kind == "common") {
                            val target = (send["target"] as? String)?.lowercase().orEmpty()
                            if (target in DESKTOP_ONLY_COMMON_TARGETS) return true
                        }
                        if (kind == "shortcut") {
                            val keys = send["keys"] as? List<*> ?: emptyList<Any?>()
                            if (keys.any { (it as? String)?.lowercase() in DESKTOP_ONLY_MODIFIER_KEYS }) {
                                return true
                            }
                        }
                    }
                }
                return false
            }

            val customs = modesMap["custom_modes"] as? List<*>
            if (customs != null) {
                for (modeAny in customs) {
                    val mode = modeAny as? Map<*, *> ?: continue
                    if (inspectComponents(mode["components"])) return true
                }
            }
            val overlays = modesMap["mode_overlays"] as? Map<*, *>
            if (overlays != null) {
                for ((presetKey, ovVal) in overlays) {
                    val pk = (presetKey as? String)?.lowercase().orEmpty()
                    if (pk == "ppt" || pk == "vibe") return true
                    val comps = if (ovVal is List<*>) ovVal else (ovVal as? Map<*, *>)?.get("components")
                    if (inspectComponents(comps)) return true
                }
            }
            return false
        }

        val ANDROID_COMMON_ACTIONS = listOf(
            "back",
            "home",
            "recents",
            "notifications",
            "quick_settings",
            "scroll_up",
            "scroll_down",
            "swipe_left",
            "swipe_right",
            "double_tap_like",
            "tap_center",
            "cursor_toggle",
            "box_nav_toggle",
            "hud_toggle",
            "page_up",
            "page_down",
            "volume_up",
            "volume_down",
            "mute",
            "play_pause",
            "previous_track",
            "next_track",
            "show_desktop",
            "overview",
            "switch_app",
            "screenshot",
            "lock_screen",
            "system_settings",
            "copy",
            "paste",
            "cut",
            "select_all",
        )

        fun generateToken(): String {
            val bytes = ByteArray(8)
            SecureRandom().nextBytes(bytes)
            return bytes.joinToString("") { "%02x".format(it) }
        }

        fun buildPairUri(ip: String, port: Int, token: String): String =
            if (token.isBlank()) "$PAIR_SCHEME://$ip:$port"
            else "$PAIR_SCHEME://$ip:$port?token=$token"

        fun buildWebConfigUrl(ip: String, port: Int, token: String): String =
            if (token.isBlank()) "http://$ip:$port/"
            else "http://$ip:$port/?token=$token"

        internal fun normalizePcmTo16kMono(raw: ByteArray, sampleRate: Int, channels: Int): ByteArray {
            if (raw.size < 2) return ByteArray(0)
            val ch = channels.coerceIn(1, 2)
            val frameBytes = 2 * ch
            val frameCount = raw.size / frameBytes
            if (frameCount == 0) return ByteArray(0)
            val mono = ShortArray(frameCount)
            for (i in 0 until frameCount) {
                val base = i * frameBytes
                val s0 = ((raw[base].toInt() and 0xFF) or (raw[base + 1].toInt() shl 8)).toShort().toInt()
                mono[i] = if (ch == 2) {
                    val s1 = ((raw[base + 2].toInt() and 0xFF) or (raw[base + 3].toInt() shl 8)).toShort().toInt()
                    ((s0 + s1) / 2).toShort()
                } else {
                    s0.toShort()
                }
            }
            val srcRate = sampleRate.coerceIn(8_000, 48_000)
            if (srcRate == 16_000) {
                val out = ByteArray(mono.size * 2)
                for (i in mono.indices) {
                    val v = mono[i].toInt()
                    out[i * 2] = (v and 0xFF).toByte()
                    out[i * 2 + 1] = ((v ushr 8) and 0xFF).toByte()
                }
                return out
            }
            val dstLen = ((mono.size.toLong() * 16_000L) / srcRate).toInt().coerceAtLeast(1)
            val out = ByteArray(dstLen * 2)
            for (i in 0 until dstLen) {
                val srcPos = i.toDouble() * srcRate / 16_000.0
                val idx = srcPos.toInt().coerceIn(0, mono.lastIndex)
                val nextIdx = (idx + 1).coerceAtMost(mono.lastIndex)
                val frac = srcPos - idx
                val sample = (mono[idx] * (1.0 - frac) + mono[nextIdx] * frac).roundToInt().coerceIn(-32768, 32767)
                out[i * 2] = (sample and 0xFF).toByte()
                out[i * 2 + 1] = ((sample ushr 8) and 0xFF).toByte()
            }
            return out
        }
    }

    private data class ConnEntry(
        val id: Long,
        val peer: String,
        val socket: Socket,
        val writeLock: Any = Any(),
        @Volatile var clientKind: String = "connecting",
        @Volatile var authed: Boolean = false,
        val connectedAtMs: Long = System.currentTimeMillis(),
    )

    private sealed class WorkerTask {
        data class Exec(
            val connId: Long,
            val msg: Map<String, Any?>,
            val replyQueue: LinkedBlockingQueue<Map<String, Any?>?>? = null,
        ) : WorkerTask()

        data class ConnClosed(val connId: Long) : WorkerTask()
        data object Shutdown : WorkerTask()
    }

    private class DragTracker {
        var active = false
        var connId = 0L
        var button = "left"
        var startX = 0f
        var startY = 0f
        var moved = false
    }

    /**
     * Suppresses stray single left-clicks that mobile touchpad clients frequently emit during or
     * right at the end of two-finger scrolling (e.g. when one finger lifts slightly before the
     * other and the trailing finger lift is mistaken for a single-finger tap).
     */
    internal class PostScrollClickGuard(
        private val suppressWindowMs: Long = 350L,
        private val cancelMoveThresholdPx: Float = 32f,
    ) {
        private var lastWheelConnId: Long = -1L
        private var lastWheelAtMs: Long = 0L
        private var movedSinceWheelPx: Float = 0f

        fun onWheel(connId: Long, nowMs: Long) {
            lastWheelConnId = connId
            lastWheelAtMs = nowMs
            movedSinceWheelPx = 0f
        }

        fun onMove(connId: Long, dx: Int, dy: Int) {
            if (connId == lastWheelConnId && lastWheelAtMs > 0L) {
                movedSinceWheelPx += kotlin.math.hypot(dx.toDouble(), dy.toDouble()).toFloat()
            }
        }

        fun onConnClosed(connId: Long) {
            if (connId == lastWheelConnId) {
                lastWheelConnId = -1L
                lastWheelAtMs = 0L
                movedSinceWheelPx = 0f
            }
        }

        fun shouldSuppressClick(connId: Long, button: String, clicks: Int, nowMs: Long): Boolean {
            if (button != "left" || clicks != 1) return false
            if (connId != lastWheelConnId || lastWheelAtMs <= 0L) return false
            val elapsed = nowMs - lastWheelAtMs
            if (elapsed < 0L || elapsed > suppressWindowMs) return false
            if (movedSinceWheelPx >= cancelMoveThresholdPx) return false
            return true
        }
    }

    private class VoiceBuffer(
        val connId: Long,
        val session: String,
        val sampleRate: Int,
        val channels: Int,
        val startedAtMs: Long = System.currentTimeMillis(),
        val pcm: ByteArrayOutputStream = ByteArrayOutputStream(),
    )

    private val lifecycleLock = Any()
    private val running = AtomicBoolean(false)
    private val stopping = AtomicBoolean(false)
    private val kickEpoch = AtomicLong(0L)
    private val nextConnId = AtomicLong(1L)
    private val activeHandlers = AtomicInteger(0)
    private val unauthedPerIp = ConcurrentHashMap<String, AtomicInteger>()
    private val boundPort = AtomicInteger(0)

    @Volatile
    private var token: String = initialToken?.takeIf { it.isNotBlank() } ?: generateToken()

    @Volatile
    private var lastError: String? = null

    @Volatile
    private var serverSocket: ServerSocket? = null

    private var acceptThread: Thread? = null
    private var workerThread: Thread? = null
    private var workerQueue: LinkedBlockingQueue<WorkerTask>? = null

    private val connections = ConcurrentHashMap<Long, ConnEntry>()
    private val modesLock = Any()

    @Volatile
    private var cachedModesJson: String? = host.loadModesJson()

    fun isRunning(): Boolean = running.get()

    fun currentToken(): String = token

    fun status(): PhoneRemoteStatus {
        val ips = host.localIpv4s()
        val hostIp = ips.firstOrNull().orEmpty()
        val port = boundPort.get().takeIf { it > 0 } ?: preferredPort
        val uri = if (hostIp.isNotBlank()) buildPairUri(hostIp, port, token) else ""
        val webUrl = if (hostIp.isNotBlank()) buildWebConfigUrl(hostIp, port, token) else ""
        val clients = connections.values
            .map { PhoneRemoteClientInfo(it.id, it.clientKind, it.peer, it.connectedAtMs, it.authed) }
            .sortedBy { it.connectedAtMs }
        return PhoneRemoteStatus(
            running = running.get(),
            hostIp = hostIp,
            allIps = ips,
            port = port,
            token = token,
            pairUri = uri,
            webConfigUrl = webUrl,
            clients = clients,
            lastError = lastError,
        )
    }

    private fun emitStatus() {
        onStatusChanged?.invoke(status())
    }

    fun start(): Result<PhoneRemoteStatus> = synchronized(lifecycleLock) {
        if (running.get()) return Result.success(status())
        val ss = bindWithFallback()
        if (ss == null) {
            val err = lastError ?: "无法监听局域网端口"
            emitStatus()
            return Result.failure(IOException(err))
        }
        serverSocket = ss
        boundPort.set(ss.localPort)
        stopping.set(false)
        running.set(true)
        lastError = null

        val queue = LinkedBlockingQueue<WorkerTask>(WORKER_QUEUE_CAPACITY)
        workerQueue = queue
        workerThread = Thread({ runWorker(queue) }, "10rh-phone-worker").apply {
            isDaemon = true
            start()
        }
        acceptThread = Thread({ runAccept(ss, queue) }, "10rh-phone-accept").apply {
            isDaemon = true
            start()
        }
        emitStatus()
        Result.success(status())
    }

    fun stop() = synchronized(lifecycleLock) {
        if (!running.get() && serverSocket == null) return
        stopping.set(true)
        // Audit P1-9: close sockets directly without acquiring per-client writeLocks (which can
        // block indefinitely on a half-open peer) so stop/disconnect/rotate never cause ANRs.
        kickAllConnections()
        runCatching { serverSocket?.close() }
        serverSocket = null
        workerQueue?.offer(WorkerTask.Shutdown)
        runCatching { acceptThread?.join(1500) }
        runCatching { workerThread?.join(1500) }
        acceptThread = null
        workerThread = null
        workerQueue = null
        connections.clear()
        running.set(false)
        boundPort.set(0)
        emitStatus()
    }

    fun regenerateToken(): String {
        val next = generateToken()
        token = next
        kickAllConnections()
        emitStatus()
        return next
    }

    fun disconnectAll() {
        kickAllConnections()
        emitStatus()
    }

    private fun bindWithFallback(): ServerSocket? {
        val candidates = if (preferredPort == 0) {
            listOf(0)
        } else {
            (listOf(preferredPort) + (DEFAULT_PORT..PORT_SCAN_END).filter { it != preferredPort } + listOf(0))
        }
        var lastEx: Exception? = null
        for (port in candidates) {
            try {
                val ss = ServerSocket()
                ss.reuseAddress = true
                ss.bind(InetSocketAddress(bindHost, port))
                ss.soTimeout = ACCEPT_POLL_MS
                return ss
            } catch (e: Exception) {
                lastEx = e
            }
        }
        lastError = "端口被占用：${lastEx?.message ?: "绑定失败"}"
        return null
    }

    private fun kickAllConnections() {
        kickEpoch.incrementAndGet()
        // Audit P1-9: close every socket directly without acquiring `entry.writeLock` so a
        // stalled peer can never block disconnect/token-rotation/stop threads.
        connections.values.forEach { entry ->
            runCatching { entry.socket.close() }
        }
    }

    private fun tryAcquireUnauthedIp(ip: String): Boolean {
        val counter = unauthedPerIp.computeIfAbsent(ip) { AtomicInteger(0) }
        while (true) {
            val cur = counter.get()
            if (cur >= 2) return false
            if (counter.compareAndSet(cur, cur + 1)) return true
        }
    }

    private fun releaseUnauthedIp(ip: String) {
        val counter = unauthedPerIp[ip] ?: return
        if (counter.decrementAndGet() <= 0) {
            unauthedPerIp.remove(ip, counter)
        }
    }

    private fun runAccept(ss: ServerSocket, queue: LinkedBlockingQueue<WorkerTask>) {
        while (!stopping.get()) {
            try {
                val socket = ss.accept()
                val peerIp = socket.inetAddress?.hostAddress ?: "unknown"
                if (activeHandlers.incrementAndGet() > MAX_CONCURRENT_HANDLERS) {
                    activeHandlers.decrementAndGet()
                    runCatching { socket.close() }
                    continue
                }
                if (!tryAcquireUnauthedIp(peerIp)) {
                    activeHandlers.decrementAndGet()
                    runCatching { socket.close() }
                    continue
                }
                Thread({
                    var holdsPreAuth = true
                    val releasePreAuth = {
                        if (holdsPreAuth) {
                            holdsPreAuth = false
                            releaseUnauthedIp(peerIp)
                        }
                    }
                    try {
                        handleConnection(socket, queue, releasePreAuth)
                    } finally {
                        releasePreAuth()
                        activeHandlers.decrementAndGet()
                    }
                }, "10rh-phone-conn-${socket.port}").apply {
                    isDaemon = true
                    start()
                }
            } catch (_: SocketTimeoutException) {
                continue
            } catch (e: IOException) {
                if (!stopping.get()) {
                    lastError = "局域网服务中断：${e.message}"
                    running.set(false)
                    emitStatus()
                }
                break
            }
        }
    }

    private fun sendEnvelope(entry: ConnEntry, payload: Map<String, Any?>): Boolean = runCatching {
        val json = MiniJson.stringify(payload)
        synchronized(entry.writeLock) {
            PhoneRemoteWs.sendText(entry.socket.getOutputStream(), json)
        }
        true
    }.getOrDefault(false)

    private fun broadcast(payload: Map<String, Any?>, exceptConnId: Long? = null, authedOnly: Boolean = false) {
        val json = MiniJson.stringify(payload)
        connections.values.forEach { entry ->
            if (exceptConnId != null && entry.id == exceptConnId) return@forEach
            if (authedOnly && !entry.authed) return@forEach
            runCatching {
                synchronized(entry.writeLock) {
                    PhoneRemoteWs.sendText(entry.socket.getOutputStream(), json)
                }
            }
        }
    }

    private fun buildHelloEnvelope(): Map<String, Any?> {
        val caps = mutableListOf(
            "keyboard",
            "mouse",
            "text",
            "shortcut",
            "media",
            "actions",
            "launch_app",
            "clipboard",
            "mode_sync",
            "app_icons",
            "common_actions",
            "act",
        )
        if (host.isVoiceReady()) {
            caps.add("voice")
        }
        val apps = host.listLaunchableApps().map { app ->
            mapOf("id" to app.id, "name" to app.name)
        }
        return envelope(
            "hello",
            mapOf(
                "protocol" to PROTOCOL_VERSION,
                "os" to "android",
                "android_tv_mode" to host.isTelevisionMode(),
                "version" to host.appVersion(),
                "hostname" to host.deviceName(),
                "caps" to caps,
                "apps" to apps,
                "auth_required" to true,
                "input_allowed" to host.isInputAllowed(),
                "server_app" to "10remotehub",
                "common_actions" to ANDROID_COMMON_ACTIONS,
            ),
            null,
        )
    }

    private fun handleConnection(
        socket: Socket,
        queue: LinkedBlockingQueue<WorkerTask>,
        onAuthed: () -> Unit,
    ) {
        val connId = nextConnId.getAndIncrement()
        val peer = socket.inetAddress?.hostAddress ?: "unknown"
        var registeredWs = false
        try {
            socket.tcpNoDelay = true
            socket.soTimeout = 5_000
            val input = socket.getInputStream()
            val output = socket.getOutputStream()
            when (val outcome = PhoneRemoteWs.readHandshakeOrHttp(input, output)) {
                PhoneRemoteWs.HandshakeOutcome.AlreadyResponded -> return
                is PhoneRemoteWs.HandshakeOutcome.PlainHttp -> {
                    handleHttpRequest(outcome.request, output)
                    return
                }
                PhoneRemoteWs.HandshakeOutcome.WebSocketUpgraded -> Unit
            }

            if (connections.size >= MAX_CLIENTS) {
                PhoneRemoteWs.sendText(output, MiniJson.stringify(errorEnvelope("SERVER_BUSY", "连接数已满", null)))
                PhoneRemoteWs.sendClose(output)
                return
            }

            val entry = ConnEntry(connId, peer, socket)
            connections[connId] = entry
            registeredWs = true
            emitStatus()

            if (!sendEnvelope(entry, buildHelloEnvelope())) return
            socket.soTimeout = READ_POLL_MS
            connectionLoop(entry, input, output, queue, onAuthed)
        } catch (_: Exception) {
            // Normal disconnect or malformed client
        } finally {
            if (registeredWs) {
                connections.remove(connId)
                queue.offer(WorkerTask.ConnClosed(connId))
                emitStatus()
            }
            runCatching { socket.close() }
        }
    }

    private fun extractHttpToken(req: PhoneRemoteWs.HttpRequest): String {
        val fromQuery = req.queryParams["token"]?.trim().orEmpty()
        if (fromQuery.isNotEmpty()) return fromQuery
        val fromHeader = req.headers["x-auth-token"]?.trim().orEmpty()
        if (fromHeader.isNotEmpty()) return fromHeader
        val auth = req.headers["authorization"]?.trim().orEmpty()
        if (auth.startsWith("Bearer ", ignoreCase = true)) {
            return auth.substring(7).trim()
        }
        return ""
    }

    private fun sendJsonHttp(output: OutputStream, statusCode: Int, statusText: String, payload: Any?) {
        val bytes = MiniJson.stringify(payload).toByteArray(Charsets.UTF_8)
        PhoneRemoteWs.writeHttpResponse(
            output = output,
            statusCode = statusCode,
            statusText = statusText,
            contentType = "application/json; charset=utf-8",
            body = bytes,
        )
    }

    private fun requireHttpToken(req: PhoneRemoteWs.HttpRequest, output: OutputStream): Boolean {
        val supplied = extractHttpToken(req)
        if (supplied == token) return true
        runCatching { Thread.sleep(AUTH_FAIL_DELAY_MS) }
        sendJsonHttp(
            output,
            401,
            "Unauthorized",
            linkedMapOf(
                "ok" to false,
                "error" to "AUTH_FAILED",
                "message" to "配对码不正确，请核对设备显示的配对码",
            ),
        )
        return false
    }

    private fun handleHttpRequest(req: PhoneRemoteWs.HttpRequest, output: OutputStream) {
        when {
            req.method == "GET" && (req.path == "/" || req.path == "/index.html") -> {
                val html = PhoneRemoteWebPage.renderHtml().toByteArray(Charsets.UTF_8)
                PhoneRemoteWs.writeHttpResponse(
                    output = output,
                    statusCode = 200,
                    statusText = "OK",
                    contentType = "text/html; charset=utf-8",
                    body = html,
                )
            }
            req.method == "GET" && req.path == "/api/status" -> {
                if (!requireHttpToken(req, output)) return
                val payload = LinkedHashMap<String, Any?>()
                payload["ok"] = true
                payload.putAll(host.configStatusSummary())
                sendJsonHttp(output, 200, "OK", payload)
            }
            req.method == "GET" && req.path == "/api/backup" -> {
                if (!requireHttpToken(req, output)) return
                val raw = host.exportConfigBackupJson()
                if (raw.isNullOrBlank()) {
                    sendJsonHttp(
                        output,
                        501,
                        "Not Implemented",
                        linkedMapOf("ok" to false, "message" to "当前设备暂未开启配置导出接口"),
                    )
                    return
                }
                val bytes = raw.toByteArray(Charsets.UTF_8)
                PhoneRemoteWs.writeHttpResponse(
                    output = output,
                    statusCode = 200,
                    statusText = "OK",
                    contentType = "application/json; charset=utf-8",
                    body = bytes,
                    extraHeaders = mapOf(
                        "Content-Disposition" to "attachment; filename=\"10remotehub-android-backup.json\"",
                    ),
                )
            }
            req.method == "POST" && req.path == "/api/backup" -> {
                if (!requireHttpToken(req, output)) return
                val replace = req.queryParams["mode"]?.trim().equals("replace", ignoreCase = true)
                val bodyText = String(req.body, Charsets.UTF_8)
                val res = host.importConfigBackupJson(bodyText, replace)
                res.fold(
                    onSuccess = { msg ->
                        sendJsonHttp(
                            output,
                            200,
                            "OK",
                            linkedMapOf("ok" to true, "message" to msg),
                        )
                    },
                    onFailure = { err ->
                        sendJsonHttp(
                            output,
                            400,
                            "Bad Request",
                            linkedMapOf("ok" to false, "message" to (err.message ?: "导入配置失败")),
                        )
                    },
                )
            }
            req.method == "POST" && req.path == "/api/control" -> {
                if (!requireHttpToken(req, output)) return
                val parsed = MiniJson.parseObject(String(req.body, Charsets.UTF_8))
                if (parsed == null) {
                    sendJsonHttp(
                        output,
                        400,
                        "Bad Request",
                        linkedMapOf("ok" to false, "message" to "请求体必须是 JSON 对象"),
                    )
                    return
                }
                val action = parsed.str("action")
                val ok = when (action) {
                    "select_remote" -> host.selectRemoteById(parsed.str("id"))
                    "set_remapping" -> host.setRemappingEnabledFromRemote(parsed.boolVal("enabled", true))
                    "set_autostart" -> host.setAutoStartOnBootFromRemote(parsed.boolVal("enabled", true))
                    else -> false
                }
                if (!ok) {
                    sendJsonHttp(
                        output,
                        400,
                        "Bad Request",
                        linkedMapOf("ok" to false, "message" to "无效的控制动作或遥控器不存在"),
                    )
                } else {
                    sendJsonHttp(
                        output,
                        200,
                        "OK",
                        linkedMapOf("ok" to true, "status" to host.configStatusSummary()),
                    )
                }
            }
            req.method == "POST" && req.path == "/api/adb/enable-accessibility" -> {
                if (!requireHttpToken(req, output)) return
                val res = host.webEnableAccessibilityViaLocalAdb()
                val ok = res["ok"] == true
                sendJsonHttp(output, if (ok) 200 else 200, "OK", res)
            }
            req.method == "GET" && req.path == "/api/remotes" -> {
                if (!requireHttpToken(req, output)) return
                val payload = LinkedHashMap<String, Any?>()
                payload["ok"] = true
                payload.putAll(host.webRemotesDetail())
                sendJsonHttp(output, 200, "OK", payload)
            }
            req.method == "GET" && req.path == "/api/remote-photo" -> {
                if (!requireHttpToken(req, output)) return
                val id = req.queryParams["id"].orEmpty().trim()
                val photo = if (id.isNotEmpty()) host.remotePhotoBytes(id) else null
                if (photo == null) {
                    sendJsonHttp(output, 404, "Not Found", linkedMapOf("ok" to false, "message" to "该遥控器暂无照片"))
                    return
                }
                PhoneRemoteWs.writeHttpResponse(
                    output = output,
                    statusCode = 200,
                    statusText = "OK",
                    contentType = photo.second,
                    body = photo.first,
                )
            }
            req.method == "POST" && req.path == "/api/remotes/create" -> {
                if (!requireHttpToken(req, output)) return
                val parsed = MiniJson.parseObject(String(req.body, Charsets.UTF_8)) ?: emptyMap()
                val res = host.webCreateRemote(
                    name = parsed.str("name"),
                    transport = parsed.str("transport", "bluetooth"),
                    deviceName = parsed.str("deviceName"),
                    deviceAddress = parsed.str("deviceAddress"),
                )
                res.fold(
                    onSuccess = { remote ->
                        sendJsonHttp(output, 200, "OK", linkedMapOf("ok" to true, "remote" to remote))
                    },
                    onFailure = { err ->
                        sendJsonHttp(output, 400, "Bad Request", linkedMapOf("ok" to false, "message" to (err.message ?: "新建遥控器失败")))
                    },
                )
            }
            req.method == "POST" && req.path == "/api/remotes/rename" -> {
                if (!requireHttpToken(req, output)) return
                val parsed = MiniJson.parseObject(String(req.body, Charsets.UTF_8)) ?: emptyMap()
                val ok = host.webRenameRemote(parsed.str("id"), parsed.str("name"))
                sendJsonHttp(
                    output,
                    if (ok) 200 else 400,
                    if (ok) "OK" else "Bad Request",
                    linkedMapOf("ok" to ok, "message" to if (ok) "已重命名" else "重命名失败"),
                )
            }
            req.method == "POST" && req.path == "/api/remotes/delete" -> {
                if (!requireHttpToken(req, output)) return
                val parsed = MiniJson.parseObject(String(req.body, Charsets.UTF_8)) ?: emptyMap()
                val ok = host.webDeleteRemote(parsed.str("id"))
                sendJsonHttp(
                    output,
                    if (ok) 200 else 400,
                    if (ok) "OK" else "Bad Request",
                    linkedMapOf("ok" to ok, "message" to if (ok) "已删除遥控器" else "找不到要删除的遥控器"),
                )
            }
            req.method == "POST" && req.path == "/api/remotes/photo" -> {
                if (!requireHttpToken(req, output)) return
                val parsed = MiniJson.parseObject(String(req.body, Charsets.UTF_8)) ?: emptyMap()
                val res = host.webUploadRemotePhoto(
                    parsed.str("id"),
                    parsed.str("photoBase64"),
                    parsed.str("mime", "image/jpeg"),
                )
                res.fold(
                    onSuccess = {
                        sendJsonHttp(output, 200, "OK", linkedMapOf("ok" to true, "message" to "遥控器照片已上传保存"))
                    },
                    onFailure = { err ->
                        sendJsonHttp(output, 400, "Bad Request", linkedMapOf("ok" to false, "message" to (err.message ?: "上传照片失败")))
                    },
                )
            }
            req.method == "POST" && req.path == "/api/learn/start" -> {
                if (!requireHttpToken(req, output)) return
                val state = LinkedHashMap<String, Any?>()
                state["ok"] = true
                state.putAll(host.webStartKeyLearn())
                sendJsonHttp(output, 200, "OK", state)
            }
            req.method == "POST" && req.path == "/api/learn/stop" -> {
                if (!requireHttpToken(req, output)) return
                host.webStopKeyLearn()
                sendJsonHttp(output, 200, "OK", linkedMapOf("ok" to true))
            }
            req.method == "GET" && req.path == "/api/learn/poll" -> {
                if (!requireHttpToken(req, output)) return
                val state = LinkedHashMap<String, Any?>()
                state["ok"] = true
                state.putAll(host.webPollKeyLearn())
                sendJsonHttp(output, 200, "OK", state)
            }
            req.method == "POST" && req.path == "/api/bindings/save" -> {
                if (!requireHttpToken(req, output)) return
                val parsed = MiniJson.parseObject(String(req.body, Charsets.UTF_8)) ?: emptyMap()
                val remoteId = parsed.str("remoteId")
                val bindingMap = parsed.objVal("binding") ?: emptyMap()
                val res = host.webSaveBinding(remoteId, bindingMap)
                res.fold(
                    onSuccess = { saved ->
                        sendJsonHttp(output, 200, "OK", linkedMapOf("ok" to true, "binding" to saved))
                    },
                    onFailure = { err ->
                        sendJsonHttp(output, 400, "Bad Request", linkedMapOf("ok" to false, "message" to (err.message ?: "保存按键失败")))
                    },
                )
            }
            req.method == "POST" && req.path == "/api/bindings/delete" -> {
                if (!requireHttpToken(req, output)) return
                val parsed = MiniJson.parseObject(String(req.body, Charsets.UTF_8)) ?: emptyMap()
                val ok = host.webDeleteBinding(parsed.str("remoteId"), parsed.str("bindingId"))
                sendJsonHttp(
                    output,
                    if (ok) 200 else 400,
                    if (ok) "OK" else "Bad Request",
                    linkedMapOf("ok" to ok, "message" to if (ok) "已删除按键" else "删除按键失败"),
                )
            }
            req.method == "POST" && req.path == "/api/layers/save" -> {
                if (!requireHttpToken(req, output)) return
                val parsed = MiniJson.parseObject(String(req.body, Charsets.UTF_8)) ?: emptyMap()
                val passthroughOpt = if (parsed.containsKey("passthrough")) {
                    parsed.boolVal("passthrough", false)
                } else {
                    null
                }
                val res = host.webSaveAppLayer(
                    parsed.str("remoteId"),
                    parsed.str("packageName"),
                    parsed.str("appName"),
                    parsed.boolVal("enabled", true),
                    passthroughOpt,
                    parsed.str("copyFromLayerId"),
                    parsed.boolVal("overwrite", false),
                )
                res.fold(
                    onSuccess = { layer ->
                        sendJsonHttp(output, 200, "OK", linkedMapOf("ok" to true, "layer" to layer))
                    },
                    onFailure = { err ->
                        sendJsonHttp(output, 400, "Bad Request", linkedMapOf("ok" to false, "message" to (err.message ?: "保存应用专属层失败")))
                    },
                )
            }
            req.method == "POST" && req.path == "/api/layers/delete" -> {
                if (!requireHttpToken(req, output)) return
                val parsed = MiniJson.parseObject(String(req.body, Charsets.UTF_8)) ?: emptyMap()
                val ok = host.webDeleteAppLayer(parsed.str("remoteId"), parsed.str("layerId"))
                sendJsonHttp(
                    output,
                    if (ok) 200 else 400,
                    if (ok) "OK" else "Bad Request",
                    linkedMapOf("ok" to ok, "message" to if (ok) "已删除应用专属层" else "删除应用专属层失败"),
                )
            }
            req.method == "POST" && req.path == "/api/layers/override" -> {
                if (!requireHttpToken(req, output)) return
                val parsed = MiniJson.parseObject(String(req.body, Charsets.UTF_8)) ?: emptyMap()
                val ok = host.webSaveLayerOverride(
                    parsed.str("remoteId"),
                    parsed.str("layerId"),
                    parsed.str("bindingId"),
                    parsed.str("slot", "single"),
                    parsed.objVal("spec"),
                )
                sendJsonHttp(
                    output,
                    if (ok) 200 else 400,
                    if (ok) "OK" else "Bad Request",
                    linkedMapOf("ok" to ok, "message" to if (ok) "已保存应用专属动作" else "保存应用专属动作失败"),
                )
            }
            req.method == "GET" && req.path == "/api/panel-modes" -> {
                if (!requireHttpToken(req, output)) return
                val saved = synchronized(modesLock) {
                    cachedModesJson?.let { MiniJson.parseObject(it) }
                } ?: linkedMapOf<String, Any?>(
                    "v" to 1,
                    "app" to "feishu-remote",
                    "custom_modes" to emptyList<Any?>(),
                    "mode_overlays" to emptyMap<String, Any?>(),
                )
                val apps = host.listLaunchableApps().map { mapOf("id" to it.id, "name" to it.name) }
                sendJsonHttp(
                    output,
                    200,
                    "OK",
                    linkedMapOf(
                        "ok" to true,
                        "modes" to saved,
                        "apps" to apps,
                        "common_actions" to ANDROID_COMMON_ACTIONS,
                    ),
                )
            }
            req.method == "POST" && req.path == "/api/panel-modes" -> {
                if (!requireHttpToken(req, output)) return
                val parsed = MiniJson.parseObject(String(req.body, Charsets.UTF_8))
                if (parsed == null) {
                    sendJsonHttp(output, 400, "Bad Request", linkedMapOf("ok" to false, "message" to "面板配置必须是 JSON 对象"))
                    return
                }
                val clean = LinkedHashMap<String, Any?>()
                clean["v"] = 1
                clean["app"] = "feishu-remote"
                clean["custom_modes"] = (parsed["custom_modes"] as? List<*>) ?: emptyList<Any?>()
                clean["mode_overlays"] = (parsed["mode_overlays"] as? Map<*, *>) ?: emptyMap<String, Any?>()
                parsed["last_mode"]?.let { clean["last_mode"] = it }
                clean["updated_at_ms"] = System.currentTimeMillis()
                val raw = MiniJson.stringify(clean)
                synchronized(modesLock) {
                    cachedModesJson = raw
                    host.saveModesJson(raw)
                }
                broadcast(eventEnvelope("modes_updated", mapOf("modes" to clean)), authedOnly = true)
                sendJsonHttp(
                    output,
                    200,
                    "OK",
                    linkedMapOf(
                        "ok" to true,
                        "message" to "小程序面板已保存，并已实时同步给已连接的微信小程序",
                        "modes" to clean,
                    ),
                )
            }
            else -> {
                sendJsonHttp(
                    output,
                    404,
                    "Not Found",
                    linkedMapOf("ok" to false, "message" to "接口不存在"),
                )
            }
        }
    }

    private fun connectionLoop(
        entry: ConnEntry,
        input: java.io.InputStream,
        output: OutputStream,
        queue: LinkedBlockingQueue<WorkerTask>,
        onAuthed: () -> Unit,
    ) {
        val deadline = System.currentTimeMillis() + HANDSHAKE_TIMEOUT_MS
        val myEpoch = kickEpoch.get()
        val fragState = PhoneRemoteWs.FragmentState()
        var lastActivity = System.currentTimeMillis()
        var pingSentAt = 0L
        var lastInputCheckAt = 0L
        var inputAllowedCached = true
        var lastBlockedNotifyAt = 0L
        var inputBlocked = false
        var preAuthPings = 0

        while (!stopping.get() && kickEpoch.get() == myEpoch) {
            val now = System.currentTimeMillis()
            if (!entry.authed && now >= deadline) {
                sendEnvelope(entry, errorEnvelope("AUTH_FAILED", "配对超时", null))
                runCatching { synchronized(entry.writeLock) { PhoneRemoteWs.sendClose(output) } }
                return
            }
            val frame = try {
                // Audit P2-3: cap unauthenticated WebSocket messages to 64 KiB (12 MB only after auth).
                val maxBytes = if (entry.authed) PhoneRemoteWs.MAX_WS_MESSAGE_BYTES else 64 * 1024
                val f = PhoneRemoteWs.readFrame(input, fragState, maxBytes)
                lastActivity = System.currentTimeMillis()
                pingSentAt = 0L
                f
            } catch (_: SocketTimeoutException) {
                if (entry.authed) {
                    val cur = System.currentTimeMillis()
                    if (pingSentAt > 0L) {
                        if (cur - pingSentAt >= HEARTBEAT_PONG_TIMEOUT_MS) return
                    } else if (cur - lastActivity >= HEARTBEAT_IDLE_MS) {
                        val ok = runCatching {
                            synchronized(entry.writeLock) { PhoneRemoteWs.sendPing(output) }
                            true
                        }.getOrDefault(false)
                        if (!ok) return
                        pingSentAt = cur
                    }
                }
                continue
            } catch (_: IOException) {
                return
            }

            if (stopping.get() || kickEpoch.get() != myEpoch) return

            val text = when (frame) {
                is PhoneRemoteWs.WsFrame.Text -> frame.text
                is PhoneRemoteWs.WsFrame.Binary, is PhoneRemoteWs.WsFrame.Pong -> continue
                is PhoneRemoteWs.WsFrame.Ping -> {
                    // Audit P1-9: cap pre-auth pings so unauthenticated peers cannot flood writes.
                    if (!entry.authed) {
                        if (preAuthPings >= 3) continue
                        preAuthPings += 1
                    }
                    val ok = runCatching {
                        synchronized(entry.writeLock) { PhoneRemoteWs.sendPong(output, frame.payload) }
                        true
                    }.getOrDefault(false)
                    if (!ok) return
                    continue
                }
                PhoneRemoteWs.WsFrame.Close -> {
                    runCatching { synchronized(entry.writeLock) { PhoneRemoteWs.sendClose(output) } }
                    return
                }
            }

            val parsed = MiniJson.parseObject(text)
            if (parsed == null) {
                if (!sendEnvelope(entry, errorEnvelope("BAD_REQUEST", "消息必须是 JSON 对象", null))) return
                continue
            }
            val mid = (parsed["id"] as? String)?.takeIf { it.isNotEmpty() }
            val mtype = parsed.str("type")
            if (mtype.isEmpty()) {
                if (!sendEnvelope(entry, errorEnvelope("BAD_REQUEST", "缺少消息 type", mid))) return
                continue
            }

            if (mtype == "client_hello") {
                val data = parsed.objVal("data")
                if (data == null) {
                    sendEnvelope(entry, errorEnvelope("BAD_REQUEST", "client_hello.data 格式错误", mid))
                    continue
                }
                val supplied = data.str("token")
                if (supplied != token) {
                    runCatching { Thread.sleep(AUTH_FAIL_DELAY_MS) }
                    sendEnvelope(entry, errorEnvelope("AUTH_FAILED", "配对码错误", mid))
                    runCatching { synchronized(entry.writeLock) { PhoneRemoteWs.sendClose(output) } }
                    return
                }
                entry.clientKind = data.str("client", "weixin")
                entry.authed = true
                onAuthed()
                if (!sendEnvelope(entry, ackEnvelope(mid))) return
                emitStatus()
                continue
            }

            if (mtype == "ping") {
                if (!entry.authed) {
                    if (preAuthPings >= 3) continue
                    preAuthPings += 1
                }
                val t = parsed.objVal("data")?.get("t")
                val pongData = if (t != null) mapOf("t" to t) else emptyMap<String, Any?>()
                if (!sendEnvelope(entry, envelope("pong", pongData, null))) return
                continue
            }

            if (!entry.authed) {
                if (!sendEnvelope(entry, errorEnvelope("AUTH_FAILED", "请先配对", mid))) return
                return
            }

            // Fast-path non-input messages handled directly on connection thread
            when (mtype) {
                "list_apps" -> {
                    val apps = host.listLaunchableApps().map { mapOf("id" to it.id, "name" to it.name) }
                    if (!sendEnvelope(entry, envelope("list_apps", mapOf("apps" to apps), mid))) return
                    continue
                }
                "app_icon" -> {
                    val appId = parsed.objVal("data")?.str("app_id").orEmpty()
                    val png = host.appIconPngBase64(appId)
                    val resp = if (!png.isNullOrBlank()) {
                        envelope("app_icon", mapOf("app_id" to appId, "png" to png), mid)
                    } else {
                        errorEnvelope("UNSUPPORTED", "没有可用的图标", mid)
                    }
                    if (!sendEnvelope(entry, resp)) return
                    continue
                }
                "modes_sync" -> {
                    for (reply in handleModesSync(entry.id, parsed, mid)) {
                        if (!sendEnvelope(entry, reply)) return
                    }
                    continue
                }
                "list_shortcuts" -> {
                    if (!sendEnvelope(entry, envelope("list_shortcuts", mapOf("names" to emptyList<String>()), mid))) return
                    continue
                }
                "file_begin", "file_chunk", "file_end" -> {
                    if (!sendEnvelope(entry, errorEnvelope("UNSUPPORTED", "文件互传暂未开放", mid))) return
                    continue
                }
            }

            // Accessibility input gate notification
            if (isInputMessageType(mtype)) {
                val cur = System.currentTimeMillis()
                if (cur - lastInputCheckAt >= 1_000L) {
                    inputAllowedCached = host.isInputAllowed()
                    lastInputCheckAt = cur
                }
                if (!inputAllowedCached) {
                    inputBlocked = true
                    if (cur - lastBlockedNotifyAt >= 3_000L) {
                        lastBlockedNotifyAt = cur
                        if (!sendEnvelope(entry, eventEnvelope("input_blocked", mapOf("os" to "android")))) return
                    }
                } else if (inputBlocked) {
                    inputBlocked = false
                    lastBlockedNotifyAt = 0L
                    if (!sendEnvelope(entry, eventEnvelope("input_allowed", emptyMap()))) return
                }
            }

            val needsReply = mid != null || mtype == "launch_app" || mtype == "clipboard_pull"
            if (needsReply) {
                val replyQ = LinkedBlockingQueue<Map<String, Any?>?>(1)
                if (!queue.offer(WorkerTask.Exec(entry.id, parsed, replyQ), 2, TimeUnit.SECONDS)) return
                val resp = replyQ.poll(8, TimeUnit.SECONDS)
                if (resp != null && !sendEnvelope(entry, resp)) return
            } else if (mtype == "mouse_move" || mtype == "mouse_wheel") {
                queue.offer(WorkerTask.Exec(entry.id, parsed, null))
            } else {
                if (!queue.offer(WorkerTask.Exec(entry.id, parsed, null), 2, TimeUnit.SECONDS)) return
            }
        }
    }

    private fun handleModesSync(
        connId: Long,
        parsed: Map<String, Any?>,
        mid: String?,
    ): List<Map<String, Any?>> {
        val data = parsed.objVal("data")
            ?: return listOfNotNull(mid?.let { errorEnvelope("BAD_REQUEST", "modes_sync.data 格式错误", it) })
        val force = data.boolVal("force", false)
        val cleanMap = LinkedHashMap<String, Any?>(data).apply { remove("force") }
        val incomingJson = MiniJson.stringify(cleanMap)
        val incomingEmpty = (cleanMap["custom_modes"] as? List<*>)?.isEmpty() != false &&
            (cleanMap["mode_overlays"] as? Map<*, *>)?.isEmpty() != false

        val out = mutableListOf<Map<String, Any?>>()
        if (mid != null) out.add(ackEnvelope(mid))

        var sendBack: Map<String, Any?>? = null
        var broadcastModes: Map<String, Any?>? = null
        synchronized(modesLock) {
            val rawSaved = cachedModesJson?.let { MiniJson.parseObject(it) }
            val saved = if (rawSaved != null && containsDesktopOnlyActions(rawSaved)) {
                // Self-heal if an older Mini-Program build previously pushed Mac/PC modes onto this Android/TV
                cachedModesJson = null
                null
            } else {
                rawSaved
            }
            val incomingDesktopPolluted = !force && containsDesktopOnlyActions(cleanMap)
            if (saved != null && !force) {
                if (MiniJson.stringify(saved) != incomingJson) {
                    sendBack = saved
                }
            } else if (incomingDesktopPolluted) {
                // Ignore unforced desktop-only bundles from older Mini-Program clients switching from PC -> Android/TV
            } else if (force || !incomingEmpty) {
                cachedModesJson = incomingJson
                host.saveModesJson(incomingJson)
                broadcastModes = cleanMap
            }
        }
        sendBack?.let { out.add(eventEnvelope("modes_updated", mapOf("modes" to it))) }
        broadcastModes?.let { b ->
            broadcast(eventEnvelope("modes_updated", mapOf("modes" to b)), exceptConnId = connId, authedOnly = true)
        }
        return out
    }

    private fun runWorker(queue: LinkedBlockingQueue<WorkerTask>) {
        val drag = DragTracker()
        val scrollGuard = PostScrollClickGuard()
        var voiceBuf: VoiceBuffer? = null
        while (true) {
            val task = try {
                queue.take()
            } catch (_: InterruptedException) {
                break
            }
            when (task) {
                is WorkerTask.Exec -> {
                    // Coalesce bursty queued fire-and-forget mouse_move events (common on congested 2.4G Wi-Fi)
                    if (task.replyQueue == null && task.msg.str("type") == "mouse_move") {
                        var sumDx = task.msg.objVal("data")?.intVal("dx") ?: 0
                        var sumDy = task.msg.objVal("data")?.intVal("dy") ?: 0
                        var coalesced = 0
                        while (coalesced < 32) {
                            val next = queue.peek() as? WorkerTask.Exec ?: break
                            if (next.connId != task.connId || next.replyQueue != null || next.msg.str("type") != "mouse_move") {
                                break
                            }
                            if (queue.poll() == null) break
                            sumDx += next.msg.objVal("data")?.intVal("dx") ?: 0
                            sumDy += next.msg.objVal("data")?.intVal("dy") ?: 0
                            coalesced += 1
                        }
                        val dx = sumDx.coerceIn(-4000, 4000)
                        val dy = sumDy.coerceIn(-4000, 4000)
                        if (dx != 0 || dy != 0) {
                            scrollGuard.onMove(task.connId, dx, dy)
                            host.moveCursor(dx, dy)
                            if (drag.active && drag.connId == task.connId) {
                                drag.moved = true
                            }
                        }
                    } else {
                        val reply = executeMessage(task.connId, task.msg, drag, scrollGuard, voiceBuf) { nextVoice ->
                            voiceBuf = nextVoice
                        }
                        task.replyQueue?.offer(reply)
                    }
                }
                is WorkerTask.ConnClosed -> {
                    if (drag.active && drag.connId == task.connId) {
                        drag.active = false
                    }
                    scrollGuard.onConnClosed(task.connId)
                    if (voiceBuf?.connId == task.connId) {
                        voiceBuf = null
                    }
                }
                WorkerTask.Shutdown -> break
            }
        }
    }

    private fun executeMessage(
        connId: Long,
        msg: Map<String, Any?>,
        drag: DragTracker,
        scrollGuard: PostScrollClickGuard,
        currentVoice: VoiceBuffer?,
        setVoice: (VoiceBuffer?) -> Unit,
    ): Map<String, Any?>? {
        val mtype = msg.str("type")
        val mid = (msg["id"] as? String)?.takeIf { it.isNotEmpty() }
        val data = msg.objVal("data") ?: emptyMap()

        return try {
            when (mtype) {
                "mouse_move" -> {
                    val dx = data.intVal("dx").coerceIn(-4000, 4000)
                    val dy = data.intVal("dy").coerceIn(-4000, 4000)
                    if (dx != 0 || dy != 0) {
                        scrollGuard.onMove(connId, dx, dy)
                        host.moveCursor(dx, dy)
                        if (drag.active && drag.connId == connId) {
                            drag.moved = true
                        }
                    }
                    mid?.let { ackEnvelope(it) }
                }
                "mouse_click" -> {
                    val btn = data.str("button", "left").lowercase()
                    val clicks = data.intVal("clicks", 1).coerceIn(1, 5)
                    val nowMs = System.currentTimeMillis()
                    if (!scrollGuard.shouldSuppressClick(connId, btn, clicks, nowMs)) {
                        host.clickCursor(btn, clicks)
                    }
                    mid?.let { ackEnvelope(it) }
                }
                "mouse_down" -> {
                    val btn = data.str("button", "left").lowercase()
                    val (cx, cy) = host.cursorPosition()
                    drag.active = true
                    drag.connId = connId
                    drag.button = btn
                    drag.startX = cx
                    drag.startY = cy
                    drag.moved = false
                    mid?.let { ackEnvelope(it) }
                }
                "mouse_up" -> {
                    if (drag.active && drag.connId == connId) {
                        val (ex, ey) = host.cursorPosition()
                        val movedEnough = drag.moved && (abs(ex - drag.startX) > 12f || abs(ey - drag.startY) > 12f)
                        if (drag.button == "left" && movedEnough) {
                            host.dragCursor(drag.startX, drag.startY, ex, ey)
                        } else {
                            host.clickCursor(drag.button, 1)
                        }
                        drag.active = false
                    }
                    mid?.let { ackEnvelope(it) }
                }
                "mouse_wheel" -> {
                    val dx = data.intVal("dx").coerceIn(-2000, 2000)
                    val dy = data.intVal("dy").coerceIn(-2000, 2000)
                    if (dx != 0 || dy != 0) {
                        scrollGuard.onWheel(connId, System.currentTimeMillis())
                        host.scrollWheel(dx, dy)
                    }
                    mid?.let { ackEnvelope(it) }
                }
                "mouse" -> {
                    if (data.str("action") == "click") {
                        val btn = data.str("button", "left").lowercase()
                        val clicks = data.intVal("clicks", 1).coerceIn(1, 5)
                        val nowMs = System.currentTimeMillis()
                        if (!scrollGuard.shouldSuppressClick(connId, btn, clicks, nowMs)) {
                            host.clickCursor(btn, clicks)
                        }
                    } else {
                        val dx = data.intVal("dx").coerceIn(-4000, 4000)
                        val dy = data.intVal("dy").coerceIn(-4000, 4000)
                        if (dx != 0 || dy != 0) {
                            scrollGuard.onMove(connId, dx, dy)
                            host.moveCursor(dx, dy)
                        }
                    }
                    mid?.let { ackEnvelope(it) }
                }
                "keyboard" -> {
                    val key = data.str("key")
                    val action = data.str("action", "press")
                    if (key.isNotEmpty()) host.handleKey(key, action)
                    mid?.let { ackEnvelope(it) }
                }
                "shortcut" -> {
                    val keys = data.strList("keys").take(8)
                    if (keys.isNotEmpty()) host.handleCombo(keys)
                    mid?.let { ackEnvelope(it) }
                }
                "media" -> {
                    val action = data.str("action")
                    if (action.isNotEmpty()) host.handleMedia(action)
                    mid?.let { ackEnvelope(it) }
                }
                "action" -> {
                    val name = data.str("name")
                    if (name.isNotEmpty()) host.handleSemanticAction(name)
                    mid?.let { ackEnvelope(it) }
                }
                "common" -> {
                    val name = data.str("name")
                    if (name.isEmpty() || !host.handleCommonAction(name)) {
                        mid?.let { errorEnvelope("UNSUPPORTED", "安卓端暂不支持「$name」", it) }
                    } else {
                        mid?.let { ackEnvelope(it) }
                    }
                }
                "window" -> {
                    val op = data.str("op")
                    if (op.isNotEmpty()) host.handleWindowOp(op)
                    mid?.let { ackEnvelope(it) }
                }
                "act" -> {
                    executeAct(data, mid)
                }
                "text" -> {
                    val raw = data.str("text")
                    val safe = truncateUtf8(raw, MAX_TEXT_BYTES)
                    if (safe.isNotEmpty()) host.commitText(safe)
                    mid?.let { ackEnvelope(it) }
                }
                "launch_app" -> {
                    val appId = data.str("app_id")
                    val res = host.launchApp(appId)
                    if (res.isSuccess) {
                        ackEnvelope(mid)
                    } else {
                        errorEnvelope("LAUNCH_FAILED", res.exceptionOrNull()?.message ?: "启动应用失败", mid)
                    }
                }
                "clipboard_push" -> {
                    host.clipboardSet(truncateUtf8(data.str("text"), MAX_TEXT_BYTES))
                    mid?.let { ackEnvelope(it) }
                }
                "clipboard_pull" -> {
                    val text = truncateUtf8(host.clipboardGet(), MAX_TEXT_BYTES)
                    envelope("clipboard_data", mapOf("text" to text), mid)
                }
                "voice_down" -> {
                    if (host.isVoiceReady()) {
                        val session = data.str("session", "default")
                        val fmt = data.objVal("format")
                        val sr = fmt?.intVal("sample_rate", 16_000) ?: 16_000
                        val ch = fmt?.intVal("channels", 1) ?: 1
                        setVoice(VoiceBuffer(connId, session, sr, ch))
                    }
                    mid?.let { ackEnvelope(it) }
                }
                "audio_chunk" -> {
                    val vb = currentVoice
                    val session = data.str("session", "default")
                    if (vb != null && vb.connId == connId && vb.session == session) {
                        val b64 = data.str("bytes")
                        val raw = runCatching { PhoneRemoteWs.base64Decode(b64) }.getOrNull()
                        if (raw != null && raw.isNotEmpty()) {
                            val norm = normalizePcmTo16kMono(raw, vb.sampleRate, vb.channels)
                            if (vb.pcm.size() + norm.size <= MAX_VOICE_BYTES &&
                                System.currentTimeMillis() - vb.startedAtMs <= 60_000L
                            ) {
                                vb.pcm.write(norm)
                            }
                        }
                    }
                    null
                }
                "voice_up" -> {
                    val vb = currentVoice
                    val session = data.str("session", "default")
                    if (vb != null && vb.connId == connId && vb.session == session) {
                        setVoice(null)
                        val bytes = vb.pcm.toByteArray()
                        if (bytes.isNotEmpty()) {
                            host.onVoicePcmFinished(bytes)
                        }
                    }
                    mid?.let { ackEnvelope(it) }
                }
                else -> mid?.let { errorEnvelope("UNSUPPORTED", "不支持: $mtype", it) }
            }
        } catch (e: Exception) {
            mid?.let { errorEnvelope("INTERNAL", e.message ?: "执行失败", it) }
        }
    }

    private fun executeAct(data: Map<String, Any?>, mid: String?): Map<String, Any?>? {
        val kind = data.str("kind")
        val target = data.str("target")
        return when (kind) {
            "common" -> if (host.handleCommonAction(target)) mid?.let { ackEnvelope(it) }
            else mid?.let { errorEnvelope("UNSUPPORTED", "不支持的常用动作：$target", it) }
            "toggle_app", "file" -> {
                val res = host.launchApp(target)
                if (res.isSuccess) mid?.let { ackEnvelope(it) }
                else mid?.let { errorEnvelope("LAUNCH_FAILED", res.exceptionOrNull()?.message ?: "打开失败", it) }
            }
            "close_window" -> {
                host.handleWindowOp("close")
                mid?.let { ackEnvelope(it) }
            }
            "minimize_window", "quit_app" -> {
                host.handleWindowOp("minimize")
                mid?.let { ackEnvelope(it) }
            }
            "mouse" -> {
                val btn = target.ifBlank { "left" }.lowercase()
                host.clickCursor(btn, 1)
                mid?.let { ackEnvelope(it) }
            }
            "shortcut" -> {
                val keys = data.strList("keys").ifEmpty { target.split("+").map { it.trim() }.filter { it.isNotEmpty() } }
                if (keys.isNotEmpty()) host.handleCombo(keys)
                mid?.let { ackEnvelope(it) }
            }
            else -> mid?.let { errorEnvelope("UNSUPPORTED", "不支持的动作：$kind", it) }
        }
    }

    private fun isInputMessageType(mtype: String): Boolean = mtype in setOf(
        "keyboard", "mouse_move", "mouse_click", "mouse_down", "mouse_up", "mouse_wheel",
        "mouse", "text", "shortcut", "media", "action", "act", "common", "window",
    )

    private fun truncateUtf8(s: String, maxBytes: Int): String {
        val bytes = s.toByteArray(Charsets.UTF_8)
        if (bytes.size <= maxBytes) return s
        var end = maxBytes
        while (end > 0 && (bytes[end].toInt() and 0xC0) == 0x80) end--
        return String(bytes, 0, end, Charsets.UTF_8)
    }

    private fun envelope(type: String, data: Map<String, Any?>, id: String?): Map<String, Any?> =
        if (!id.isNullOrEmpty()) {
            linkedMapOf("v" to PROTOCOL_VERSION, "type" to type, "id" to id, "data" to data)
        } else {
            linkedMapOf("v" to PROTOCOL_VERSION, "type" to type, "data" to data)
        }

    private fun ackEnvelope(id: String?): Map<String, Any?> =
        envelope("ack", mapOf("ok" to true), id)

    private fun errorEnvelope(code: String, message: String, id: String?): Map<String, Any?> =
        envelope("error", mapOf("code" to code, "msg" to message), id)

    private fun eventEnvelope(name: String, extra: Map<String, Any?>): Map<String, Any?> {
        val body = LinkedHashMap<String, Any?>()
        body["name"] = name
        body.putAll(extra)
        return envelope("event", body, null)
    }
}

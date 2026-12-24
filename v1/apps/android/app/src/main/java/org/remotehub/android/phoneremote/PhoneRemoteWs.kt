package org.remotehub.android.phoneremote

import java.io.ByteArrayOutputStream
import java.io.EOFException
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.net.SocketTimeoutException
import java.nio.charset.StandardCharsets
import java.security.MessageDigest

/**
 * Minimal zero-dependency RFC 6455 WebSocket server framing + Base64 + SHA-1.
 * Mirrors `v1/crates/phone-remote/src/ws.rs` for 100% compatibility with the WeChat Mini-Program.
 */
internal object PhoneRemoteWs {
    private const val WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
    const val MAX_WS_MESSAGE_BYTES = 512 * 1024
    const val MAX_HTTP_BODY_BYTES = 12 * 1024 * 1024
    private const val MAX_HTTP_HEADER_BYTES = 16 * 1024
    private const val MID_FRAME_DEADLINE_MS = 10_000L
    private const val HTTP_BODY_DEADLINE_MS = 25_000L

    data class HttpRequest(
        val method: String,
        val path: String,
        val queryParams: Map<String, String>,
        val headers: Map<String, String>,
        val body: ByteArray,
    )

    sealed class HandshakeOutcome {
        data object WebSocketUpgraded : HandshakeOutcome()
        data class PlainHttp(val request: HttpRequest) : HandshakeOutcome()
        data object AlreadyResponded : HandshakeOutcome()
    }

    sealed class WsFrame {
        data class Text(val text: String) : WsFrame()
        data class Binary(val bytes: ByteArray) : WsFrame()
        data class Ping(val payload: ByteArray) : WsFrame()
        data class Pong(val payload: ByteArray) : WsFrame()
        data object Close : WsFrame()
    }

    class FragmentState {
        var opcode: Int? = null
        val payload = ByteArrayOutputStream()
    }

    private const val B64_TABLE = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"

    fun base64Encode(bytes: ByteArray): String {
        val out = StringBuilder(((bytes.size + 2) / 3) * 4)
        var i = 0
        while (i < bytes.size) {
            val b0 = bytes[i].toInt() and 0xFF
            val has1 = i + 1 < bytes.size
            val has2 = i + 2 < bytes.size
            val b1 = if (has1) bytes[i + 1].toInt() and 0xFF else 0
            val b2 = if (has2) bytes[i + 2].toInt() and 0xFF else 0
            val triple = (b0 shl 16) or (b1 shl 8) or b2
            out.append(B64_TABLE[(triple ushr 18) and 0x3F])
            out.append(B64_TABLE[(triple ushr 12) and 0x3F])
            out.append(if (has1) B64_TABLE[(triple ushr 6) and 0x3F] else '=')
            out.append(if (has2) B64_TABLE[triple and 0x3F] else '=')
            i += 3
        }
        return out.toString()
    }

    fun base64Decode(input: String): ByteArray {
        val out = ByteArrayOutputStream(input.length * 3 / 4)
        var buf = 0
        var bits = 0
        for (ch in input) {
            val v = when (ch) {
                in 'A'..'Z' -> ch - 'A'
                in 'a'..'z' -> ch - 'a' + 26
                in '0'..'9' -> ch - '0' + 52
                '+' -> 62
                '/' -> 63
                '=', '\r', '\n', ' ', '\t' -> continue
                else -> throw IllegalArgumentException("Invalid base64 char")
            }
            buf = (buf shl 6) or v
            bits += 6
            if (bits >= 8) {
                bits -= 8
                out.write((buf ushr bits) and 0xFF)
            }
        }
        return out.toByteArray()
    }

    fun computeAcceptKey(secWebSocketKey: String): String {
        val digest = MessageDigest.getInstance("SHA-1")
            .digest((secWebSocketKey.trim() + WS_GUID).toByteArray(StandardCharsets.UTF_8))
        return base64Encode(digest)
    }

    fun acceptWebSocket(input: InputStream, output: OutputStream) {
        when (readHandshakeOrHttp(input, output)) {
            HandshakeOutcome.WebSocketUpgraded -> Unit
            is HandshakeOutcome.PlainHttp -> {
                writeHttpResponse(
                    output,
                    400,
                    "Bad Request",
                    "text/plain; charset=utf-8",
                    "WebSocket upgrade required".toByteArray(StandardCharsets.UTF_8),
                )
                throw IOException("Missing WebSocket upgrade headers")
            }
            HandshakeOutcome.AlreadyResponded -> throw IOException("Malformed HTTP request")
        }
    }

    /**
     * Multiplexes incoming TCP connections on the LAN port:
     * - If `Upgrade: websocket` + `Sec-WebSocket-Key` are present, completes the RFC 6455 101 handshake.
     * - Otherwise parses the plain HTTP/1.1 request (method, path, query, headers, optional body up to [maxBodyBytes])
     *   so the built-in web config page, phone-to-TV wireless push, and curl CLI share the exact same port.
     */
    fun readHandshakeOrHttp(
        input: InputStream,
        output: OutputStream,
        maxBodyBytes: Int = MAX_HTTP_BODY_BYTES,
        headerDeadlineMs: Long = 5_000L,
    ): HandshakeOutcome {
        val buf = ByteArrayOutputStream(1024)
        var matched = 0
        val deadline = System.currentTimeMillis() + headerDeadlineMs
        while (buf.size() < MAX_HTTP_HEADER_BYTES) {
            if (System.currentTimeMillis() >= deadline) {
                throw SocketTimeoutException("HTTP/WebSocket handshake deadline exceeded")
            }
            val b = input.read()
            if (b < 0) throw EOFException("EOF during HTTP/WebSocket handshake")
            buf.write(b)
            matched = when {
                matched == 0 && b == '\r'.code -> 1
                matched == 1 && b == '\n'.code -> 2
                matched == 2 && b == '\r'.code -> 3
                matched == 3 && b == '\n'.code -> 4
                b == '\r'.code -> 1
                else -> 0
            }
            if (matched == 4) break
        }
        if (matched != 4) {
            runCatching {
                writeHttpResponse(
                    output,
                    400,
                    "Bad Request",
                    "text/plain; charset=utf-8",
                    "HTTP headers too large or malformed".toByteArray(StandardCharsets.UTF_8),
                )
            }
            return HandshakeOutcome.AlreadyResponded
        }

        val reqText = String(buf.toByteArray(), StandardCharsets.UTF_8)
        val lines = reqText.split("\r\n").filter { it.isNotEmpty() }
        if (lines.isEmpty()) {
            runCatching {
                writeHttpResponse(output, 400, "Bad Request", "text/plain; charset=utf-8", ByteArray(0))
            }
            return HandshakeOutcome.AlreadyResponded
        }
        val reqParts = lines[0].split(' ')
        if (reqParts.size < 2) {
            runCatching {
                writeHttpResponse(output, 400, "Bad Request", "text/plain; charset=utf-8", ByteArray(0))
            }
            return HandshakeOutcome.AlreadyResponded
        }
        val method = reqParts[0].trim().uppercase()
        val rawTarget = reqParts[1].trim()
        val qIdx = rawTarget.indexOf('?')
        val path = if (qIdx >= 0) rawTarget.substring(0, qIdx) else rawTarget
        val rawQuery = if (qIdx >= 0) rawTarget.substring(qIdx + 1) else ""
        val queryParams = parseQueryParams(rawQuery)

        val headers = LinkedHashMap<String, String>()
        for (i in 1 until lines.size) {
            val line = lines[i]
            val colon = line.indexOf(':')
            if (colon > 0) {
                val k = line.substring(0, colon).trim().lowercase()
                val v = line.substring(colon + 1).trim()
                headers[k] = v
            }
        }

        val wsKey = headers["sec-websocket-key"]?.takeIf { it.isNotEmpty() }
        val hasUpgrade = headers["upgrade"]?.equals("websocket", ignoreCase = true) == true
        if (hasUpgrade && wsKey != null) {
            val accept = computeAcceptKey(wsKey)
            val resp = "HTTP/1.1 101 Switching Protocols\r\n" +
                "Upgrade: websocket\r\n" +
                "Connection: Upgrade\r\n" +
                "Sec-WebSocket-Accept: $accept\r\n\r\n"
            output.write(resp.toByteArray(StandardCharsets.US_ASCII))
            output.flush()
            return HandshakeOutcome.WebSocketUpgraded
        }

        val contentLength = headers["content-length"]?.toIntOrNull()?.coerceAtLeast(0) ?: 0
        if (contentLength > maxBodyBytes) {
            runCatching {
                writeHttpResponse(
                    output,
                    413,
                    "Payload Too Large",
                    "application/json; charset=utf-8",
                    """{"ok":false,"message":"上传的配置备份超过 12 MB 上限"}""".toByteArray(StandardCharsets.UTF_8),
                )
            }
            return HandshakeOutcome.AlreadyResponded
        }

        val body = if (contentLength > 0) {
            val bytes = ByteArray(contentLength)
            readExactWithDeadline(input, bytes, 0, contentLength, HTTP_BODY_DEADLINE_MS)
            bytes
        } else {
            ByteArray(0)
        }
        return HandshakeOutcome.PlainHttp(
            HttpRequest(
                method = method,
                path = path,
                queryParams = queryParams,
                headers = headers,
                body = body,
            ),
        )
    }

    fun writeHttpResponse(
        output: OutputStream,
        statusCode: Int,
        statusText: String,
        contentType: String,
        body: ByteArray,
        extraHeaders: Map<String, String> = emptyMap(),
    ) {
        val sb = StringBuilder(256)
        sb.append("HTTP/1.1 ").append(statusCode).append(' ').append(statusText).append("\r\n")
        sb.append("Content-Type: ").append(contentType).append("\r\n")
        sb.append("Content-Length: ").append(body.size).append("\r\n")
        sb.append("Cache-Control: no-store\r\n")
        sb.append("Connection: close\r\n")
        for ((k, v) in extraHeaders) {
            sb.append(k).append(": ").append(v).append("\r\n")
        }
        sb.append("\r\n")
        output.write(sb.toString().toByteArray(StandardCharsets.US_ASCII))
        if (body.isNotEmpty()) output.write(body)
        output.flush()
    }

    private fun parseQueryParams(rawQuery: String): Map<String, String> {
        if (rawQuery.isBlank()) return emptyMap()
        val result = LinkedHashMap<String, String>()
        for (pair in rawQuery.split('&')) {
            if (pair.isEmpty()) continue
            val eq = pair.indexOf('=')
            val rawK = if (eq >= 0) pair.substring(0, eq) else pair
            val rawV = if (eq >= 0) pair.substring(eq + 1) else ""
            val k = runCatching { java.net.URLDecoder.decode(rawK, "UTF-8") }.getOrDefault(rawK)
            val v = runCatching { java.net.URLDecoder.decode(rawV, "UTF-8") }.getOrDefault(rawV)
            if (k.isNotEmpty()) result[k] = v
        }
        return result
    }

    private fun readExactOrTimeout(input: InputStream, dest: ByteArray, offset: Int, len: Int) =
        readExactWithDeadline(input, dest, offset, len, MID_FRAME_DEADLINE_MS)

    private fun readExactWithDeadline(
        input: InputStream,
        dest: ByteArray,
        offset: Int,
        len: Int,
        deadlineMs: Long,
    ) {
        var filled = 0
        val started = System.currentTimeMillis()
        while (filled < len) {
            try {
                val n = input.read(dest, offset + filled, len - filled)
                if (n <= 0) throw EOFException("connection closed")
                filled += n
            } catch (e: SocketTimeoutException) {
                if (System.currentTimeMillis() - started >= deadlineMs) {
                    throw IOException("Stream read stalled mid-way", e)
                }
            }
        }
    }

    fun readFrame(
        input: InputStream,
        state: FragmentState,
        maxMessageBytes: Int = MAX_WS_MESSAGE_BYTES,
    ): WsFrame {
        val maxBytes = maxMessageBytes.coerceIn(1024, MAX_WS_MESSAGE_BYTES)
        while (true) {
            val header = ByteArray(2)
            // First byte may throw SocketTimeoutException cleanly when idle.
            val first = input.read()
            if (first < 0) return WsFrame.Close
            header[0] = first.toByte()
            readExactOrTimeout(input, header, 1, 1)

            val b0 = header[0].toInt() and 0xFF
            val b1 = header[1].toInt() and 0xFF
            val fin = (b0 and 0x80) != 0
            val opcode = b0 and 0x0F
            val masked = (b1 and 0x80) != 0
            val len7 = b1 and 0x7F

            val payloadLen: Int = when {
                len7 <= 125 -> len7
                len7 == 126 -> {
                    val ext = ByteArray(2)
                    readExactOrTimeout(input, ext, 0, 2)
                    ((ext[0].toInt() and 0xFF) shl 8) or (ext[1].toInt() and 0xFF)
                }
                else -> {
                    val ext = ByteArray(8)
                    readExactOrTimeout(input, ext, 0, 8)
                    var len64 = 0L
                    for (i in 0 until 8) len64 = (len64 shl 8) or (ext[i].toLong() and 0xFFL)
                    if (len64 < 0 || len64 > maxBytes) {
                        throw IOException("WebSocket frame too large")
                    }
                    len64.toInt()
                }
            }

            val isControl = opcode == 0x8 || opcode == 0x9 || opcode == 0xA
            if (isControl && (!fin || payloadLen > 125)) {
                throw IOException("Invalid WebSocket control frame")
            }
            if (payloadLen > maxBytes ||
                (!isControl && state.payload.size() + payloadLen > maxBytes)
            ) {
                throw IOException("WebSocket message exceeds maximum size")
            }

            val maskKey = if (masked) {
                ByteArray(4).also { readExactOrTimeout(input, it, 0, 4) }
            } else null

            val payload = ByteArray(payloadLen)
            if (payloadLen > 0) {
                readExactOrTimeout(input, payload, 0, payloadLen)
                if (maskKey != null) {
                    for (i in 0 until payloadLen) {
                        payload[i] = (payload[i].toInt() xor maskKey[i and 3].toInt()).toByte()
                    }
                }
            }

            when (opcode) {
                0x8 -> return WsFrame.Close
                0x9 -> return WsFrame.Ping(payload)
                0xA -> return WsFrame.Pong(payload)
                0x1, 0x2 -> {
                    if (state.opcode != null) throw IOException("Unexpected data frame while reassembling")
                    if (fin) {
                        return if (opcode == 0x1) WsFrame.Text(String(payload, StandardCharsets.UTF_8))
                        else WsFrame.Binary(payload)
                    }
                    state.opcode = opcode
                    state.payload.reset()
                    state.payload.write(payload)
                }
                0x0 -> {
                    val orig = state.opcode ?: throw IOException("Unexpected continuation frame")
                    state.payload.write(payload)
                    if (fin) {
                        state.opcode = null
                        val completed = state.payload.toByteArray()
                        state.payload.reset()
                        return if (orig == 0x1) WsFrame.Text(String(completed, StandardCharsets.UTF_8))
                        else WsFrame.Binary(completed)
                    }
                }
                else -> throw IOException("Unsupported WebSocket opcode $opcode")
            }
        }
    }

    fun writeFrame(output: OutputStream, opcode: Int, payload: ByteArray) {
        val len = payload.size
        val hdr = ByteArrayOutputStream(10)
        hdr.write(0x80 or (opcode and 0x0F))
        when {
            len <= 125 -> hdr.write(len)
            len <= 0xFFFF -> {
                hdr.write(126)
                hdr.write((len ushr 8) and 0xFF)
                hdr.write(len and 0xFF)
            }
            else -> {
                hdr.write(127)
                val l = len.toLong()
                for (shift in 56 downTo 0 step 8) {
                    hdr.write(((l ushr shift) and 0xFFL).toInt())
                }
            }
        }
        output.write(hdr.toByteArray())
        if (payload.isNotEmpty()) output.write(payload)
        output.flush()
    }

    fun sendText(output: OutputStream, text: String) =
        writeFrame(output, 0x1, text.toByteArray(StandardCharsets.UTF_8))

    fun sendPing(output: OutputStream, payload: ByteArray = "hb".toByteArray(StandardCharsets.US_ASCII)) =
        writeFrame(output, 0x9, payload)

    fun sendPong(output: OutputStream, payload: ByteArray) =
        writeFrame(output, 0xA, payload)

    fun sendClose(output: OutputStream) =
        writeFrame(output, 0x8, ByteArray(0))
}

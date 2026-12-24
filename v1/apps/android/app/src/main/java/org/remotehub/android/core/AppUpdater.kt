package org.remotehub.android.core

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.provider.Settings
import android.util.Log
import androidx.core.content.FileProvider
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.security.KeyFactory
import java.security.MessageDigest
import java.security.PublicKey
import java.security.Signature
import java.security.spec.X509EncodedKeySpec

/**
 * In-app updates mirroring the desktop updater (`core/updater.rs`):
 * - Checks GitHub Releases API first and falls back to the official Cloudflare site `latest.json`
 *   (signed with `latest.json.sig`) when GitHub API is unreachable or rate-limited.
 * - Downloads installers/checksums preferring official Cloudflare site → GitHub direct → relay mirrors.
 * - Only trusts hashes inside a signed `SHA256SUMS.txt` (`SHA256SUMS.txt.sig`) or signed `latest.json`
 *   verified against the bundled publisher RSA public key.
 * - Compatible down to Android 7.0 (API 24): pure-Kotlin Base64 decode & gated API 26 install check.
 */
object AppUpdater {
    private const val TAG = "10RemoteHub-Update"
    const val LATEST_URL = "https://api.github.com/repos/yizhixiaoheigou/10RemoteHub/releases/latest"
    const val OFFICIAL_SITE_DOWNLOAD_BASE = "https://10remotehub.craftworklab.com/downloads/"
    const val OFFICIAL_SITE_LATEST_URL = "https://10remotehub.craftworklab.com/downloads/latest.json"
    const val OFFICIAL_GITHUB_DOWNLOAD_PREFIX =
        "https://github.com/yizhixiaoheigou/10RemoteHub/releases/download/"
    const val RELEASES_PAGE = "https://github.com/yizhixiaoheigou/10RemoteHub/releases"
    private const val PREFS = "remotehub_updater"
    private const val AUTO_CHECK_INTERVAL_MS = 12 * 60 * 60 * 1000L
    private const val MAX_APK_BYTES = 250L * 1024 * 1024

    /**
     * 国内直连 GitHub 下载常超时（12-09 小米 14 无代理实测 40 秒无响应），按顺序换官网 Cloudflare 与公益代下载线路。
     * 线路只转发文件：清单签名与安装包哈希照常校验，被改过的内容一律拒装。
     */
    internal val DOWNLOAD_MIRRORS = listOf("https://gh-proxy.com/", "https://ghfast.top/", "https://ghproxy.net/")

    private val VERSIONLESS_METADATA_NAMES = setOf(
        "sha256sums",
        "sha256sums.txt",
        "sha256sums.sig",
        "sha256sums.txt.sig",
        "checksums.txt",
        "latest.json",
        "latest.json.sig",
    )

    private data class Timeouts(val connectMs: Int, val readMs: Int)
    private val DIRECT = Timeouts(8_000, 10_000)
    private val MIRROR = Timeouts(15_000, 60_000)

    // Same publisher key as v1/crates/core/src/update-public.pem.
    private const val PUBLIC_KEY_PEM = """-----BEGIN PUBLIC KEY-----
MIIBojANBgkqhkiG9w0BAQEFAAOCAY8AMIIBigKCAYEApi1de0ZZZxZSnCJQtPmY
PhWBadea/8iCxNU93z3aQYB0FTwpP6CO8FNiOqygDUF6RR6jSldSv0mULKdn7zwy
p3Xszd6zZ0qpwGtHSSsQq4aEQ7KvXGUCcMzC/NlpdPf/DC0or7dp3mmkuh4XfIay
fdkfshWzssQejoROQAxlpxYb7ObBQwp4w4yuMBa0w/raAvUkho45hSjUFN1efXd3
RtsPtFRgzSStMMd+hQglIY6uCz9rSY27z4QpXDI2EcOAcf2QGbq/pIAxDTkcbmsV
sZdamsAZEqPO3+cx/ZErNFpzXzghSNs2Bf3h5JAS5e1XMEEm4q/skAPtKcBnm14P
diEqX5fuMlKYHQt1lPBh8uhr6C/xVpwOMp3czSpzDZX0R9gXWBgrJLXnL7x6HQzr
Uyjat50WN5Bevb9YsQOdmr+B7P3xREmx498fvo889WUx1g6PCstEbevnHAPN4G5n
oaJ0WKWCkq9j5P55noQ+CgVzKGWy2z/0LKj4S0+XKNdrAgMBAAE=
-----END PUBLIC KEY-----"""

    /** Debug builds only (set by DebugHidTestReceiver): point the check at a local test feed over plain HTTP. */
    @Volatile
    internal var testFeedUrl: String? = null

    data class ReleaseInfo(
        val version: String,
        val pageUrl: String,
        val apkName: String,
        val apkUrl: String,
        val apkSize: Long,
        val sumsUrl: String?,
        val sigUrl: String?,
        /** Pre-verified SHA-256 from a publisher-signed `latest.json` (when fetched from official site fallback). */
        val verifiedSha256: String? = null,
    )

    sealed class State {
        data object Idle : State()
        data object Checking : State()
        data class UpToDate(val current: String) : State()
        /** [prompt] is true when found by the background check and the user has not dismissed it yet. */
        data class Available(val info: ReleaseInfo, val prompt: Boolean) : State()
        data class Downloading(val info: ReleaseInfo, val percent: Int, val attempt: Int = 1) : State()
        data class ReadyToInstall(val info: ReleaseInfo, val apk: File) : State()
        data class Failed(val message: String, val info: ReleaseInfo? = null) : State()
    }

    // Checks and downloads outlive the screen that started them.
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)

    fun startCheck(ctx: Context) {
        scope.launch { checkNow(ctx.applicationContext) }
    }

    fun startDownload(ctx: Context, info: ReleaseInfo) {
        if (_state.value is State.Downloading) return
        scope.launch { downloadAndVerify(ctx.applicationContext, info) }
    }

    private val _state = MutableStateFlow<State>(State.Idle)
    val state: StateFlow<State> = _state.asStateFlow()

    fun currentVersion(ctx: Context): String = runCatching {
        ctx.packageManager.getPackageInfo(ctx.packageName, 0).versionName
    }.getOrNull().orEmpty()

    /** Background check on app open, at most every 12 h, skipping a version the user chose to skip. */
    suspend fun maybeAutoCheck(ctx: Context) {
        val prefs = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        val now = System.currentTimeMillis()
        if (now - prefs.getLong("last_check_ms", 0L) < AUTO_CHECK_INTERVAL_MS) return
        if (_state.value != State.Idle) return
        prefs.edit().putLong("last_check_ms", now).apply()
        val info = runCatching { fetchLatest(ctx) }.getOrNull() ?: return
        val skipped = prefs.getString("skipped_version", "").orEmpty()
        if (isNewer(currentVersion(ctx), info.version) && !skipped.equals(info.version, ignoreCase = true)) {
            _state.value = State.Available(info, prompt = true)
        }
    }

    suspend fun checkNow(ctx: Context) {
        _state.value = State.Checking
        _state.value = try {
            val info = fetchLatest(ctx)
            val current = currentVersion(ctx)
            if (isNewer(current, info.version)) State.Available(info, prompt = false) else State.UpToDate(current)
        } catch (e: Exception) {
            Log.w(TAG, "check failed", e)
            State.Failed("检查更新失败：${e.message ?: "网络不可用"}")
        }
    }

    fun dismissPrompt(skipVersion: Boolean, ctx: Context) {
        val s = _state.value as? State.Available ?: return
        if (skipVersion) {
            ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putString("skipped_version", s.info.version).apply()
        }
        _state.value = s.copy(prompt = false)
    }

    /** Downloads the signed checksum list (or uses pre-verified `latest.json` hash), then downloads & verifies APK. */
    suspend fun downloadAndVerify(ctx: Context, info: ReleaseInfo) {
        _state.value = State.Downloading(info, 0)
        failedLineIndices.clear()
        _state.value = try {
            withContext(Dispatchers.IO) {
                val expected = if (!info.verifiedSha256.isNullOrBlank()) {
                    info.verifiedSha256.lowercase()
                } else {
                    val sumsUrl = info.sumsUrl ?: error("发布页缺少校验清单")
                    val sigUrl = info.sigUrl ?: error("发布页缺少发布者签名")
                    val sums = viaSources(info, sumsUrl) { url, t, _ -> httpBytes(ctx, url, 1_000_000, t) }
                    val sig = viaSources(info, sigUrl) { url, t, _ -> httpBytes(ctx, url, 4_096, t) }
                    if (!verifySignature(sums, sig, publisherKey())) error("发布者签名校验未通过，已取消")
                    parseSha256Sums(String(sums, Charsets.UTF_8), info.apkName)
                        ?: error("校验清单里没有这个安装包")
                }
                val dir = File(ctx.cacheDir, "updates").apply { mkdirs() }
                dir.listFiles()?.forEach { it.delete() }
                val apk = File(dir, info.apkName)
                val actual = viaSources(info, info.apkUrl) { url, t, line -> downloadWithHash(ctx, info, url, apk, line, t) }
                if (!actual.equals(expected, ignoreCase = true)) {
                    apk.delete()
                    error("安装包校验不一致，已删除，请稍后重试")
                }
                State.ReadyToInstall(info, apk)
            }
        } catch (e: Exception) {
            Log.w(TAG, "download failed", e)
            State.Failed(e.message ?: "下载失败", info)
        }
    }

    /**
     * Opens the system installer. On Android 8.0+ (API 26), returns false and opens the per-app
     * unknown-sources toggle when not yet granted; on Android 7.x (API 24-25), proceeds directly.
     */
    fun install(ctx: Context, apk: File): Boolean {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O && !ctx.packageManager.canRequestPackageInstalls()) {
            val openedSettings = runCatching {
                ctx.startActivity(
                    Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${ctx.packageName}"))
                        .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
                )
                true
            }.getOrDefault(false)
            if (openedSettings) return false
            // Stripped Android TV ROMs often omit ACTION_MANAGE_UNKNOWN_APP_SOURCES; fall through to installer.
        }
        val uri = FileProvider.getUriForFile(ctx, "${ctx.packageName}.fileprovider", apk)
        return runCatching {
            ctx.startActivity(
                Intent(Intent.ACTION_VIEW)
                    .setDataAndType(uri, "application/vnd.android.package-archive")
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK),
            )
            true
        }.getOrDefault(false)
    }

    private fun currentDeviceAbis(): List<String> = runCatching {
        Build.SUPPORTED_ABIS?.toList().orEmpty()
    }.getOrDefault(emptyList())

    private suspend fun fetchLatest(ctx: Context): ReleaseInfo = withContext(Dispatchers.IO) {
        val customFeed = testFeedUrl
        if (customFeed != null) {
            return@withContext fetchFeedFromUrl(ctx, customFeed, allowLoopback = true)
        }
        val sources = feedSources(LATEST_URL)
        var lastError: Exception? = null
        for (feed in sources) {
            try {
                return@withContext fetchFeedFromUrl(ctx, feed, allowLoopback = false)
            } catch (e: SecurityException) {
                throw e
            } catch (e: Exception) {
                Log.w(TAG, "feed failed ($feed): ${e.message}")
                lastError = e
            }
        }
        throw lastError ?: java.io.IOException("网络不可用")
    }

    private fun fetchFeedFromUrl(ctx: Context, feed: String, allowLoopback: Boolean): ReleaseInfo {
        val timeout = if (feed == LATEST_URL) Timeouts(8_000, 12_000) else Timeouts(10_000, 15_000)
        val rawBytes = httpBytes(ctx, feed, 2_000_000, timeout)
        val json = JSONObject(String(rawBytes, Charsets.UTF_8))
        val abis = currentDeviceAbis()

        // Format 1: Official site / custom `latest.json` (must verify detached `.sig`)
        if (json.has("version") && json.has("platforms")) {
            val sigUrl = "$feed.sig"
            val sigBytes = httpBytes(ctx, sigUrl, 4_096, timeout)
            if (!verifySignature(rawBytes, sigBytes, publisherKey())) {
                throw SecurityException("更新清单签名校验未通过，已取消")
            }
            return parseLatestJsonManifest(json, abis, allowLoopback)
        }

        // Format 2: GitHub Releases API JSON
        return parseGitHubReleaseJson(json, abis, allowLoopback)
    }

    internal fun preferredLatestJsonKeys(supportedAbis: List<String>): List<String> {
        val prefers64 = supportedAbis.isEmpty() || supportedAbis.any { it.contains("arm64") }
        return if (prefers64) {
            listOf("android-arm64", "android-universal", "android")
        } else {
            listOf("android-universal", "android-armv7", "android")
        }
    }

    internal fun apkFilenameMatchesVersion(apkName: String, version: String): Boolean {
        val lower = apkName.lowercase()
        val ver = normalizeVersion(version).lowercase()
        if (ver.isBlank()) return false
        return lower.contains("-$ver-") || lower.contains("_${ver}_") ||
            lower.contains("-$ver.") || lower.contains("_${ver}.")
    }

    internal fun buildReleaseFromLatestEntry(
        versionRaw: String,
        releaseUrlRaw: String,
        filenameRaw: String,
        url: String,
        sha256Raw: String,
        size: Long,
        allowLoopback: Boolean = false,
    ): ReleaseInfo {
        val version = normalizeVersion(versionRaw)
        if (!isAllowedUrl(url, allowLoopback)) error("安装包下载地址无效")
        val apkName = filenameRaw.ifBlank { url.substringAfterLast('/').substringBefore('?') }
        if (!apkFilenameMatchesVersion(apkName, version)) {
            error("安装包文件名（$apkName）与声明版本（$version）不匹配")
        }
        val sha256 = sha256Raw.trim().lowercase()
        if (!Regex("^[0-9a-f]{64}$").matches(sha256)) error("更新清单缺少有效的 SHA-256 校验值")
        return ReleaseInfo(
            version = version,
            pageUrl = releaseUrlRaw.ifBlank { RELEASES_PAGE },
            apkName = apkName,
            apkUrl = url,
            apkSize = size,
            sumsUrl = null,
            sigUrl = null,
            verifiedSha256 = sha256,
        )
    }

    internal fun parseLatestJsonManifest(
        json: JSONObject,
        supportedAbis: List<String>,
        allowLoopback: Boolean = false,
    ): ReleaseInfo {
        val platforms = json.optJSONObject("platforms") ?: error("更新清单缺少平台信息")
        val entry = preferredLatestJsonKeys(supportedAbis).firstNotNullOfOrNull { platforms.optJSONObject(it) }
            ?: error("这一版没有提供适配本机的 Android 安装包")
        return buildReleaseFromLatestEntry(
            versionRaw = json.optString("version"),
            releaseUrlRaw = json.optString("release_url"),
            filenameRaw = entry.optString("filename"),
            url = entry.optString("url"),
            sha256Raw = entry.optString("sha256"),
            size = entry.optLong("size"),
            allowLoopback = allowLoopback,
        )
    }

    internal fun parseGitHubReleaseJson(
        json: JSONObject,
        supportedAbis: List<String>,
        allowLoopback: Boolean = false,
    ): ReleaseInfo {
        val version = normalizeVersion(json.optString("tag_name").ifBlank { json.optString("name") })
        val assets = json.optJSONArray("assets") ?: error("发布页没有安装包")
        val candidates = mutableListOf<JSONObject>()
        var sums: String? = null
        var sig: String? = null
        for (i in 0 until assets.length()) {
            val a = assets.getJSONObject(i)
            val name = a.optString("name")
            val url = a.optString("browser_download_url")
            if (!isAllowedUrl(url, allowLoopback)) continue
            when {
                name.endsWith(".apk", ignoreCase = true) -> candidates.add(a)
                name.equals("SHA256SUMS.txt", ignoreCase = true) -> sums = url
                name.equals("SHA256SUMS.txt.sig", ignoreCase = true) -> sig = url
            }
        }
        val bestName = selectBestApkAssetName(candidates.map { it.optString("name") }, supportedAbis)
            ?: error("这一版没有提供适配本机的 Android 安装包")
        if (!apkFilenameMatchesVersion(bestName, version)) {
            error("安装包文件名（$bestName）与发布标签版本（$version）不匹配")
        }
        val selected = candidates.first { it.optString("name") == bestName }
        return ReleaseInfo(
            version = version,
            pageUrl = json.optString("html_url").ifBlank { RELEASES_PAGE },
            apkName = selected.optString("name"),
            apkUrl = selected.optString("browser_download_url"),
            apkSize = selected.optLong("size"),
            sumsUrl = sums,
            sigUrl = sig,
        )
    }

    internal fun selectBestApkAssetName(candidateNames: List<String>, supportedAbis: List<String>): String? {
        val prefers64 = supportedAbis.isEmpty() || supportedAbis.any { it.contains("arm64") }
        fun score(name: String): Int {
            val lower = name.lowercase()
            if (!lower.endsWith(".apk")) return 0
            return if (prefers64) {
                when {
                    lower.contains("arm64") || lower.contains("aarch64") -> 100
                    lower.contains("universal") -> 90
                    lower.contains("armv7") || lower.contains("armeabi") -> 40
                    else -> 60
                }
            } else {
                when {
                    lower.contains("universal") -> 100
                    lower.contains("armv7") || lower.contains("armeabi") -> 95
                    lower.contains("arm64") || lower.contains("aarch64") -> 0
                    else -> 60
                }
            }
        }
        return candidateNames.maxByOrNull { score(it) }?.takeIf { score(it) > 0 }
    }

    private fun isAllowedUrl(url: String, allowLoopback: Boolean): Boolean =
        url.startsWith("https://") || (allowLoopback && url.startsWith("http://127.0.0.1:"))

    private fun open(ctx: Context, url: String, t: Timeouts = Timeouts(20_000, 30_000)): HttpURLConnection =
        (URL(url).openConnection() as HttpURLConnection).apply {
            connectTimeout = t.connectMs
            readTimeout = t.readMs
            instanceFollowRedirects = true
            setRequestProperty("User-Agent", "10RemoteHub-Android/${currentVersion(ctx)}")
            setRequestProperty(
                "Accept",
                when {
                    url == LATEST_URL -> "application/vnd.github+json"
                    url.endsWith(".json") -> "application/json"
                    else -> "application/octet-stream"
                },
            )
        }

    internal fun isUnexpectedHtmlResponse(contentType: String?): Boolean {
        val lower = contentType?.lowercase().orEmpty()
        return lower.contains("text/html") || lower.contains("application/xhtml")
    }

    private fun httpBytes(ctx: Context, url: String, limit: Int, t: Timeouts = Timeouts(20_000, 30_000)): ByteArray {
        val c = open(ctx, url, t)
        try {
            if (c.responseCode !in 200..299) throw java.io.IOException("服务器返回 ${c.responseCode}")
            if (isUnexpectedHtmlResponse(c.contentType)) {
                throw java.io.IOException("线路返回网页而非更新文件（可能尚未同步）")
            }
            val out = ByteArrayOutputStream()
            c.inputStream.use { input ->
                val buf = ByteArray(16 * 1024)
                while (true) {
                    val n = input.read(buf)
                    if (n < 0) break
                    out.write(buf, 0, n)
                    if (out.size() > limit) error("响应过大")
                }
            }
            return out.toByteArray()
        } finally {
            c.disconnect()
        }
    }

    /** 官网 Cloudflare / 直连 GitHub 不通时依次换备用线路；记录本次更新已失败的线路，避免后续文件重复白等。 */
    private val failedLineIndices = java.util.Collections.synchronizedSet(mutableSetOf<Int>())

    private fun <T> viaSources(info: ReleaseInfo, url: String, block: (url: String, t: Timeouts, line: Int) -> T): T {
        var last: java.io.IOException? = null
        val sources = downloadSources(url)
        sources.forEachIndexed { i, src ->
            val line = i + 1
            if (i in failedLineIndices && i < sources.lastIndex) return@forEachIndexed
            if (line > 1) _state.value = State.Downloading(info, 0, line)
            val isRelay = DOWNLOAD_MIRRORS.any { src.startsWith(it) }
            val timeout = if (isRelay) MIRROR else DIRECT
            try {
                return block(src, timeout, line)
            } catch (e: java.io.IOException) {
                Log.w(TAG, "line $line failed (${URL(src).host}): ${e.message}")
                failedLineIndices.add(i)
                last = e
            }
        }
        throw java.io.IOException("官网、直连和备用线路都没下载成功，请稍后再试（${last?.message ?: "超时"}）")
    }

    internal fun feedSources(feedUrl: String): List<String> =
        if (feedUrl.trim() == LATEST_URL) listOf(LATEST_URL, OFFICIAL_SITE_LATEST_URL) else listOf(feedUrl.trim())

    internal fun officialSiteDownloadUrl(url: String): String? {
        val clean = url.substringBefore('?').substringBefore('#')
        if (!clean.startsWith(OFFICIAL_GITHUB_DOWNLOAD_PREFIX)) return null
        val rest = clean.removePrefix(OFFICIAL_GITHUB_DOWNLOAD_PREFIX)
        val slash = rest.indexOf('/')
        if (slash <= 0 || slash >= rest.lastIndex) return null
        val tag = rest.substring(0, slash)
        val filename = rest.substring(slash + 1)
        if (!isSafeSegment(tag) || !isSafeSegment(filename)) return null
        return if (filename.lowercase() in VERSIONLESS_METADATA_NAMES) {
            "$OFFICIAL_SITE_DOWNLOAD_BASE$tag/$filename"
        } else {
            "$OFFICIAL_SITE_DOWNLOAD_BASE$filename"
        }
    }

    private fun isSafeSegment(seg: String): Boolean =
        seg.isNotEmpty() &&
            seg.length <= 200 &&
            '/' !in seg &&
            '\\' !in seg &&
            ".." !in seg &&
            seg.none { it.code < 0x20 || it == ' ' }

    /** 官方 GitHub Release 地址优先走官网 Cloudflare Pages，失败顺延 GitHub 直连与三个公益代下载线路；本机测试地址只直连。 */
    internal fun downloadSources(url: String): List<String> {
        val out = mutableListOf<String>()
        officialSiteDownloadUrl(url)?.let { out.add(it) }
        out.add(url)
        if (url.startsWith("https://github.com/")) {
            DOWNLOAD_MIRRORS.forEach { out.add(it + url) }
        }
        return out
    }

    private fun downloadWithHash(ctx: Context, info: ReleaseInfo, url: String, dest: File, attempt: Int, t: Timeouts): String {
        val c = open(ctx, url, t)
        try {
            if (c.responseCode !in 200..299) throw java.io.IOException("服务器返回 ${c.responseCode}")
            if (isUnexpectedHtmlResponse(c.contentType)) {
                throw java.io.IOException("线路返回网页而非安装包（可能尚未同步）")
            }
            val total = c.contentLengthLong.takeIf { it > 0 } ?: info.apkSize
            val md = MessageDigest.getInstance("SHA-256")
            var done = 0L
            var lastPercent = -1
            c.inputStream.use { input ->
                dest.outputStream().use { output ->
                    val buf = ByteArray(64 * 1024)
                    while (true) {
                        val n = input.read(buf)
                        if (n < 0) break
                        output.write(buf, 0, n)
                        md.update(buf, 0, n)
                        done += n
                        if (done > MAX_APK_BYTES) error("安装包过大")
                        val p = if (total > 0) (done * 100 / total).toInt().coerceIn(0, 100) else 0
                        if (p != lastPercent) {
                            lastPercent = p
                            _state.value = State.Downloading(info, p, attempt)
                        }
                    }
                }
            }
            return md.digest().joinToString("") { "%02x".format(it) }
        } finally {
            c.disconnect()
        }
    }

    private fun publisherKey(): PublicKey = parsePublicKeyPem(PUBLIC_KEY_PEM)

    // ---------- pure helpers (unit tested & API 24+ safe) ----------

    /** Pure-Kotlin RFC 4648 Base64 decoder (works on Android 7.0 / API 24 and plain JVM unit tests). */
    internal fun decodeBase64(input: String): ByteArray {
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
                else -> throw IllegalArgumentException("Invalid Base64 character: $ch")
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

    internal fun parsePublicKeyPem(pem: String): PublicKey {
        val body = pem.lines().filterNot { it.startsWith("-----") }.joinToString("").trim()
        return KeyFactory.getInstance("RSA").generatePublic(X509EncodedKeySpec(decodeBase64(body)))
    }

    internal fun verifySignature(data: ByteArray, signature: ByteArray, key: PublicKey): Boolean = runCatching {
        Signature.getInstance("SHA256withRSA").run {
            initVerify(key)
            update(data)
            verify(signature)
        }
    }.getOrDefault(false)

    /** Standard `shasum -a 256` lines: `<64 hex>  <name>` (also accepts the `*<name>` binary marker). */
    internal fun parseSha256Sums(text: String, assetName: String): String? =
        text.lineSequence().mapNotNull { line ->
            val m = Regex("""^([0-9a-fA-F]{64})\s+\*?(.+?)\s*$""").find(line) ?: return@mapNotNull null
            m.groupValues[1].lowercase().takeIf { m.groupValues[2] == assetName }
        }.firstOrNull()

    internal fun normalizeVersion(raw: String): String = raw.trim().removePrefix("v").removePrefix("V")

    internal fun isNewer(current: String, candidate: String): Boolean = compareVersions(candidate, current) > 0

    /** SemVer 2.0 precedence: a release beats its pre-releases (1.0.0 > 1.0.0-rc.1 > 1.0.0-alpha.62). */
    internal fun compareVersions(a: String, b: String): Int {
        fun split(v: String): Pair<List<Int>, List<String>> {
            val core = normalizeVersion(v).substringBefore('+')
            val main = core.substringBefore('-')
            val pre = if ('-' in core) core.substringAfter('-').split('.') else emptyList()
            return main.split('.').map { it.toIntOrNull() ?: 0 } to pre
        }
        val (am, ap) = split(a)
        val (bm, bp) = split(b)
        for (i in 0 until maxOf(am.size, bm.size)) {
            val d = am.getOrElse(i) { 0 }.compareTo(bm.getOrElse(i) { 0 })
            if (d != 0) return d
        }
        if (ap.isEmpty() || bp.isEmpty()) return bp.size.coerceAtMost(1) - ap.size.coerceAtMost(1)
        for (i in 0 until minOf(ap.size, bp.size)) {
            val x = ap[i]
            val y = bp[i]
            val xn = x.toIntOrNull()
            val yn = y.toIntOrNull()
            val d = when {
                xn != null && yn != null -> xn.compareTo(yn)
                xn != null -> -1
                yn != null -> 1
                else -> x.lowercase().compareTo(y.lowercase())
            }
            if (d != 0) return d
        }
        return ap.size.compareTo(bp.size)
    }
}

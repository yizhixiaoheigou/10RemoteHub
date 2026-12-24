//! Platform-independent in-app update protocol: SemVer comparison, dual-format
//! manifest parsing (GitHub Releases API & `latest.json`), `SHA256SUMS` matching,
//! strict URL/filename validation, and update preference persistence.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::fs;
use std::path::Path;
use thiserror::Error;

pub const DEFAULT_UPDATE_FEED_URL: &str =
    "https://api.github.com/repos/yizhixiaoheigou/10RemoteHub/releases/latest";
pub const OFFICIAL_SITE_DOWNLOAD_BASE: &str = "https://10remotehub.craftworklab.com/downloads/";
pub const OFFICIAL_SITE_LATEST_FEED_URL: &str =
    "https://10remotehub.craftworklab.com/downloads/latest.json";
pub const OFFICIAL_GITHUB_RELEASE_DOWNLOAD_PREFIX: &str =
    "https://github.com/yizhixiaoheigou/10RemoteHub/releases/download/";
pub const DEFAULT_RELEASES_PAGE_URL: &str =
    "https://github.com/yizhixiaoheigou/10RemoteHub/releases";
pub const MAX_MANIFEST_BYTES: usize = 2_000_000;
/// 国内直连 GitHub 的下载地址常超时（2026-12-09 无代理手机实测 40 秒无响应），按顺序换这些代下载线路。
/// 线路只转发文件：清单签名与安装包 SHA-256 照常校验，被改过的内容一律拒装。同日实测可用且内容一致。
pub const GITHUB_DOWNLOAD_MIRRORS: [&str; 3] =
    ["https://gh-proxy.com/", "https://ghfast.top/", "https://ghproxy.net/"];

fn is_safe_url_segment(seg: &str) -> bool {
    !seg.is_empty()
        && seg.len() <= 200
        && !seg.contains('/')
        && !seg.contains('\\')
        && !seg.contains("..")
        && !seg.bytes().any(|b| b.is_ascii_control() || b == b' ')
}

fn is_versionless_release_metadata(filename: &str) -> bool {
    let lower = filename.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "sha256sums"
            | "sha256sums.txt"
            | "sha256sums.sig"
            | "sha256sums.txt.sig"
            | "checksums.txt"
            | "latest.json"
            | "latest.json.sig"
    )
}

/// 将官方 GitHub Release 附件地址映射为官网 Cloudflare Pages 镜像地址：
/// - 安装包本身文件名含版本号，映射为 `.../downloads/<filename>`；
/// - `SHA256SUMS.txt` / `.sig` 等无版本号元数据按 tag 隔离到 `.../downloads/<tag>/<filename>`，
///   避免发版瞬间官网尚未同步时把上一版的签名清单当作本版（此时返回 404，自动顺延到下一条线路）。
pub fn official_site_download_url(url: &str) -> Option<String> {
    let clean = url.split(['?', '#']).next()?;
    let rest = clean.strip_prefix(OFFICIAL_GITHUB_RELEASE_DOWNLOAD_PREFIX)?;
    let (tag, filename) = rest.split_once('/')?;
    if !is_safe_url_segment(tag) || !is_safe_url_segment(filename) {
        return None;
    }
    if is_versionless_release_metadata(filename) {
        Some(format!("{OFFICIAL_SITE_DOWNLOAD_BASE}{tag}/{filename}"))
    } else {
        Some(format!("{OFFICIAL_SITE_DOWNLOAD_BASE}{filename}"))
    }
}

/// 检查更新顺序：默认源先问 GitHub Releases API（避免漏检刚发的新版），失败或限流时自动回退到官网
/// `latest.json`（同样强制通过内置公钥校验 `latest.json.sig`）。自定义源和本机测试源只请求自身。
pub fn default_update_feed_sources(feed_url: &str) -> Vec<String> {
    let trimmed = feed_url.trim();
    if trimmed == DEFAULT_UPDATE_FEED_URL {
        vec![
            DEFAULT_UPDATE_FEED_URL.to_string(),
            OFFICIAL_SITE_LATEST_FEED_URL.to_string(),
        ]
    } else {
        vec![trimmed.to_string()]
    }
}

/// 下载顺序：
/// - 本项目官方 GitHub Release 附件：官网 Cloudflare Pages 优先 → GitHub 直连 → 三个公益代下载线路；
/// - 其他 GitHub 地址：直连 → 三个公益代下载线路；
/// - 自定义更新源与本机测试地址：只直连。
/// 所有线路只转发字节，清单数字签名与安装包 SHA-256 校验逻辑完全不变。
pub fn github_download_sources(url: &str) -> Vec<String> {
    let mut out = Vec::with_capacity(2 + GITHUB_DOWNLOAD_MIRRORS.len());
    if let Some(site_url) = official_site_download_url(url) {
        out.push(site_url);
    }
    out.push(url.to_string());
    if url.starts_with("https://github.com/") {
        out.extend(GITHUB_DOWNLOAD_MIRRORS.iter().map(|m| format!("{m}{url}")));
    }
    out
}
pub const MAX_INSTALLER_BYTES: u64 = 250_000_000;
pub const MAX_PRE_UPDATE_BACKUPS: usize = 10;
pub const BUNDLED_UPDATE_PUBLIC_KEY_PEM: &str = include_str!("update-public.pem");

#[derive(Debug, Error, PartialEq, Eq)]
pub enum UpdateError {
    #[error("版本号格式无效：{0}")]
    InvalidVersion(String),
    #[error("更新源地址无效：{0}")]
    InvalidUrl(String),
    #[error("更新清单解析失败：{0}")]
    InvalidManifest(String),
    #[error("当前版本发布未包含适配本平台（{0}）的安装包")]
    AssetNotFound(String),
    #[error("安装包文件名无效：{0}")]
    InvalidAssetName(String),
    #[error("校验值格式无效：{0}")]
    InvalidChecksum(String),
    #[error("更新清单缺少或未通过官方发布者数字签名验证：{0}")]
    InvalidSignature(String),
    #[error("安装包完整性校验未通过（SHA-256 不匹配），已取消安装")]
    ChecksumMismatch,
}

/// Returns the canonical platform-architecture asset key for this host.
pub fn current_platform_target() -> &'static str {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        "macos-arm64"
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        "macos-x64"
    }
    #[cfg(all(target_os = "windows", target_arch = "x86_64"))]
    {
        "win-x64"
    }
    #[cfg(all(target_os = "windows", target_arch = "aarch64"))]
    {
        "win-arm64"
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    {
        "linux-x64"
    }
    #[cfg(all(target_os = "linux", target_arch = "aarch64"))]
    {
        "linux-arm64"
    }
    #[cfg(not(any(
        all(target_os = "macos", target_arch = "aarch64"),
        all(target_os = "macos", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "x86_64"),
        all(target_os = "windows", target_arch = "aarch64"),
        all(target_os = "linux", target_arch = "x86_64"),
        all(target_os = "linux", target_arch = "aarch64"),
    )))]
    {
        "unknown"
    }
}

/// Strict SemVer 2.0.0 representation with pre-release precedence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub pre: Vec<PreIdent>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreIdent {
    Numeric(u64),
    AlphaNum(String),
}

impl Ord for PreIdent {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Numeric(a), Self::Numeric(b)) => a.cmp(b),
            (Self::Numeric(_), Self::AlphaNum(_)) => Ordering::Less,
            (Self::AlphaNum(_), Self::Numeric(_)) => Ordering::Greater,
            (Self::AlphaNum(a), Self::AlphaNum(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for PreIdent {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl SemVer {
    pub fn parse(raw: &str) -> Result<Self, UpdateError> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        let without_build = without_v.split('+').next().unwrap_or(without_v);
        let (core, pre_part) = match without_build.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (without_build, None),
        };
        let mut nums = core.split('.');
        let major = nums
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or_else(|| UpdateError::InvalidVersion(raw.to_string()))?;
        let minor = nums
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or_else(|| UpdateError::InvalidVersion(raw.to_string()))?;
        let patch = nums
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        if nums.next().is_some() {
            return Err(UpdateError::InvalidVersion(raw.to_string()));
        }

        let mut pre = Vec::new();
        if let Some(p) = pre_part {
            if p.is_empty() {
                return Err(UpdateError::InvalidVersion(raw.to_string()));
            }
            for seg in p.split('.') {
                if seg.is_empty() {
                    return Err(UpdateError::InvalidVersion(raw.to_string()));
                }
                if seg.bytes().all(|b| b.is_ascii_digit()) {
                    let n = seg
                        .parse::<u64>()
                        .map_err(|_| UpdateError::InvalidVersion(raw.to_string()))?;
                    pre.push(PreIdent::Numeric(n));
                } else {
                    pre.push(PreIdent::AlphaNum(seg.to_ascii_lowercase()));
                }
            }
        }

        Ok(Self {
            major,
            minor,
            patch,
            pre,
        })
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                // Stable release takes precedence over pre-release (1.0.0 > 1.0.0-alpha.1)
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

pub fn is_newer_version(current: &str, candidate: &str) -> Result<bool, UpdateError> {
    let cur = SemVer::parse(current)?;
    let cand = SemVer::parse(candidate)?;
    Ok(cand > cur)
}

/// Validates that an update manifest or installer download URL uses HTTPS
/// (with optional loopback HTTP for automated tests).
pub fn validate_update_url(url: &str, allow_loopback_http: bool) -> Result<String, UpdateError> {
    let trimmed = url.trim();
    if trimmed.is_empty()
        || trimmed.len() > 2048
        || trimmed.bytes().any(|b| b.is_ascii_control() || b == b' ')
    {
        return Err(UpdateError::InvalidUrl(
            "地址不能为空且不能包含空格或控制字符".to_string(),
        ));
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("https://") {
        let host = &trimmed[8..];
        if host.is_empty() || host.starts_with('/') {
            return Err(UpdateError::InvalidUrl("HTTPS 地址缺少主机名".to_string()));
        }
        return Ok(trimmed.to_string());
    }
    if allow_loopback_http
        && (lower.starts_with("http://127.0.0.1:")
            || lower.starts_with("http://localhost:")
            || lower.starts_with("http://[::1]:"))
    {
        return Ok(trimmed.to_string());
    }
    Err(UpdateError::InvalidUrl("仅允许使用 HTTPS 更新地址".to_string()))
}

/// Ensures an installer filename cannot escape the updates directory and has a known installer extension.
pub fn sanitize_asset_filename(name: &str) -> Result<String, UpdateError> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed.len() > 200
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.bytes().any(|b| b.is_ascii_control())
    {
        return Err(UpdateError::InvalidAssetName(name.to_string()));
    }
    let lower = trimmed.to_ascii_lowercase();
    let allowed = lower.ends_with(".pkg")
        || lower.ends_with(".dmg")
        || lower.ends_with(".exe")
        || lower.ends_with(".msi")
        || lower.ends_with(".deb")
        || lower.ends_with(".appimage");
    if !allowed {
        return Err(UpdateError::InvalidAssetName(name.to_string()));
    }
    Ok(trimmed.to_string())
}

pub fn normalize_sha256(raw: &str) -> Result<String, UpdateError> {
    let trimmed = raw
        .trim()
        .strip_prefix("sha256:")
        .unwrap_or(raw.trim())
        .trim();
    if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(UpdateError::InvalidChecksum(raw.to_string()));
    }
    Ok(trimmed.to_ascii_lowercase())
}

pub fn sha256_hex_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(64);
    for b in digest {
        out.push(HEX[usize::from(b >> 4)] as char);
        out.push(HEX[usize::from(b & 0x0f)] as char);
    }
    out
}

/// Parses standard `SHA256SUMS` / `shasum -a 256` lines and extracts the hash for `asset_name`.
pub fn parse_sha256sums_for_asset(text: &str, asset_name: &str) -> Option<String> {
    let target = asset_name.trim();
    if target.is_empty() {
        return None;
    }
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash_candidate) = parts.next() else {
            continue;
        };
        let Ok(hash) = normalize_sha256(hash_candidate) else {
            continue;
        };
        let rest = trimmed[hash_candidate.len()..].trim();
        let file_token = rest.trim_start_matches('*').trim();
        let base = file_token
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(file_token);
        if base.eq_ignore_ascii_case(target) {
            return Some(hash);
        }
    }
    None
}

/// Persisted user preferences for in-app updates (stored in `RemoteLibrary.settings`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdatePreferences {
    pub auto_check: bool,
    pub feed_url: String,
    pub skipped_version: String,
}

impl Default for UpdatePreferences {
    fn default() -> Self {
        Self {
            auto_check: true,
            feed_url: String::new(),
            skipped_version: String::new(),
        }
    }
}

impl UpdatePreferences {
    pub fn from_settings(settings: &Map<String, Value>) -> Self {
        let mut prefs = Self::default();
        if let Some(v) = settings.get("update_auto_check").and_then(Value::as_bool) {
            prefs.auto_check = v;
        }
        if let Some(v) = settings.get("update_feed_url").and_then(Value::as_str) {
            prefs.feed_url = v.trim().to_string();
        }
        if let Some(v) = settings
            .get("update_skipped_version")
            .and_then(Value::as_str)
        {
            prefs.skipped_version = v.trim().to_string();
        }
        prefs
    }

    pub fn apply_to_settings(&self, settings: &mut Map<String, Value>) {
        settings.insert("update_auto_check".to_string(), Value::Bool(self.auto_check));
        if self.feed_url.trim().is_empty() {
            settings.remove("update_feed_url");
        } else {
            settings.insert(
                "update_feed_url".to_string(),
                Value::String(self.feed_url.trim().to_string()),
            );
        }
        if self.skipped_version.trim().is_empty() {
            settings.remove("update_skipped_version");
        } else {
            settings.insert(
                "update_skipped_version".to_string(),
                Value::String(self.skipped_version.trim().to_string()),
            );
        }
    }

    pub fn effective_feed_url(&self) -> &str {
        if self.feed_url.trim().is_empty() {
            DEFAULT_UPDATE_FEED_URL
        } else {
            self.feed_url.trim()
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReleaseInfo {
    pub version: String,
    pub published_at: String,
    pub notes: String,
    pub release_url: String,
    pub asset_name: String,
    pub download_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksums_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature_url: Option<String>,
    #[serde(default)]
    pub signature_verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

fn score_github_asset(name: &str, platform_target: &str) -> u32 {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".sig") || lower.ends_with(".sha256") || lower.contains("sha256sums") {
        return 0;
    }
    match platform_target {
        "macos-arm64" => {
            let is_x64 = (lower.contains("x64") || lower.contains("x86_64") || lower.contains("intel"))
                && !lower.contains("universal");
            if is_x64 {
                0
            } else if lower.ends_with(".pkg") && (lower.contains("arm64") || lower.contains("aarch64")) {
                100
            } else if lower.ends_with(".pkg") && lower.contains("universal") {
                90
            } else if lower.ends_with(".dmg")
                && (lower.contains("arm64") || lower.contains("aarch64") || lower.contains("universal"))
            {
                60
            } else {
                0
            }
        }
        "macos-x64" => {
            let is_arm = (lower.contains("arm64") || lower.contains("aarch64"))
                && !lower.contains("universal");
            if is_arm {
                0
            } else if lower.ends_with(".pkg") && (lower.contains("x64") || lower.contains("x86_64")) {
                100
            } else if lower.ends_with(".pkg") && lower.contains("universal") {
                90
            } else if lower.ends_with(".dmg")
                && (lower.contains("x64") || lower.contains("x86_64") || lower.contains("universal"))
            {
                60
            } else {
                0
            }
        }
        "win-x64" => {
            if lower.contains("arm64") || lower.contains("aarch64") {
                0
            } else if lower.ends_with(".exe")
                && (lower.contains("win-x64") || (lower.contains("x64") && lower.contains("setup")))
            {
                100
            } else if lower.ends_with(".exe") && (lower.contains("setup") || lower.contains("win")) {
                80
            } else if lower.ends_with(".msi") && lower.contains("x64") {
                60
            } else {
                0
            }
        }
        "win-arm64" => {
            if lower.ends_with(".exe") && lower.contains("arm64") {
                100
            } else if lower.ends_with(".msi") && lower.contains("arm64") {
                60
            } else {
                0
            }
        }
        "linux-x64" => {
            if lower.ends_with(".deb") && (lower.contains("amd64") || lower.contains("x64")) {
                100
            } else if lower.ends_with(".appimage") {
                70
            } else {
                0
            }
        }
        "linux-arm64"
            if lower.ends_with(".deb")
                && (lower.contains("arm64") || lower.contains("aarch64")) =>
        {
            100
        }
        _ => 0,
    }
}

fn filename_from_url(url: &str) -> Option<String> {
    let without_query = url.split(['?', '#']).next()?;
    let last = without_query.rsplit('/').next()?;
    if last.is_empty() {
        None
    } else {
        Some(last.to_string())
    }
}

/// Bind the claimed release version to the installer filename so an attacker cannot pair an
/// unsigned spoofed version (`v9.9.9`) with an officially signed older installer (`1.0.0`) to
/// trigger a downgrade (Audit P1-6).
pub fn asset_filename_matches_version(asset_name: &str, claimed_version: &str) -> bool {
    let lower_name = asset_name.to_ascii_lowercase();
    let ver = claimed_version
        .trim()
        .trim_start_matches(['v', 'V'])
        .to_ascii_lowercase();
    if ver.is_empty() {
        return false;
    }
    [
        format!("-{ver}-"),
        format!("_{ver}_"),
        format!("-{ver}."),
        format!("_{ver}."),
    ]
    .iter()
    .any(|needle| lower_name.contains(needle))
}

/// Parses either a custom `latest.json` manifest or a GitHub Releases API response.
pub fn parse_release_manifest(
    raw_json: &str,
    platform_target: &str,
    allow_loopback_http: bool,
) -> Result<ReleaseInfo, UpdateError> {
    if raw_json.len() > MAX_MANIFEST_BYTES {
        return Err(UpdateError::InvalidManifest("更新清单体积过大".to_string()));
    }
    let root: Value = serde_json::from_str(raw_json)
        .map_err(|e| UpdateError::InvalidManifest(e.to_string()))?;
    let obj = root
        .as_object()
        .ok_or_else(|| UpdateError::InvalidManifest("更新清单必须是 JSON 对象".to_string()))?;

    // Format 1: Custom / self-hosted `latest.json`
    if let (Some(ver_raw), Some(platforms)) = (
        obj.get("version").and_then(Value::as_str),
        obj.get("platforms").and_then(Value::as_object),
    ) {
        let version = ver_raw.trim().trim_start_matches(['v', 'V']).to_string();
        SemVer::parse(&version)?;
        let entry = platforms
            .get(platform_target)
            .and_then(Value::as_object)
            .ok_or_else(|| UpdateError::AssetNotFound(platform_target.to_string()))?;
        let raw_url = entry
            .get("url")
            .and_then(Value::as_str)
            .ok_or_else(|| UpdateError::InvalidManifest("缺少安装包下载地址".to_string()))?;
        let download_url = validate_update_url(raw_url, allow_loopback_http)?;
        let raw_name = entry
            .get("filename")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| filename_from_url(&download_url))
            .ok_or_else(|| UpdateError::InvalidManifest("缺少安装包文件名".to_string()))?;
        let asset_name = sanitize_asset_filename(&raw_name)?;
        if !asset_filename_matches_version(&asset_name, &version) {
            return Err(UpdateError::InvalidManifest(format!(
                "安装包文件名（{asset_name}）与声明的版本号（{version}）不匹配，已拒绝"
            )));
        }
        let expected_sha256 = match entry.get("sha256").and_then(Value::as_str) {
            Some(h) if !h.trim().is_empty() => Some(normalize_sha256(h)?),
            _ => None,
        };
        let release_url = match obj.get("release_url").and_then(Value::as_str) {
            Some(u) if !u.trim().is_empty() => validate_update_url(u, allow_loopback_http)?,
            _ => DEFAULT_RELEASES_PAGE_URL.to_string(),
        };
        let size_bytes = entry.get("size").and_then(Value::as_u64);
        let published_at = obj
            .get("published_at")
            .or_else(|| obj.get("pub_date"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let notes = obj
            .get("notes")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();

        return Ok(ReleaseInfo {
            version,
            published_at,
            notes,
            release_url,
            asset_name,
            download_url,
            expected_sha256,
            checksums_url: None,
            signature_url: None,
            signature_verified: false,
            size_bytes,
        });
    }

    // Format 2: GitHub Releases API JSON
    if let Some(tag) = obj.get("tag_name").and_then(Value::as_str) {
        let version = tag.trim().trim_start_matches(['v', 'V']).to_string();
        SemVer::parse(&version)?;
        let assets = obj
            .get("assets")
            .and_then(Value::as_array)
            .ok_or_else(|| UpdateError::InvalidManifest("发布信息缺少 assets 列表".to_string()))?;

        let mut best_score = 0u32;
        let mut best_asset: Option<(String, String, Option<u64>)> = None;
        let mut checksums_url: Option<String> = None;
        let mut signature_url: Option<String> = None;

        for a in assets {
            let Some(aobj) = a.as_object() else {
                continue;
            };
            let Some(name) = aobj.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(url) = aobj.get("browser_download_url").and_then(Value::as_str) else {
                continue;
            };
            let lower = name.to_ascii_lowercase();
            if lower == "sha256sums"
                || lower == "sha256sums.txt"
                || lower == "checksums.txt"
            {
                if let Ok(valid) = validate_update_url(url, allow_loopback_http) {
                    checksums_url = Some(valid);
                }
                continue;
            }
            if lower == "sha256sums.sig" || lower == "sha256sums.txt.sig" {
                if let Ok(valid) = validate_update_url(url, allow_loopback_http) {
                    signature_url = Some(valid);
                }
                continue;
            }
            let score = score_github_asset(name, platform_target);
            if score > best_score {
                best_score = score;
                best_asset = Some((
                    name.to_string(),
                    url.to_string(),
                    aobj.get("size").and_then(Value::as_u64),
                ));
            }
        }

        let (raw_name, raw_url, size_bytes) =
            best_asset.ok_or_else(|| UpdateError::AssetNotFound(platform_target.to_string()))?;
        let asset_name = sanitize_asset_filename(&raw_name)?;
        if !asset_filename_matches_version(&asset_name, &version) {
            return Err(UpdateError::InvalidManifest(format!(
                "安装包文件名（{asset_name}）与发布标签版本（{version}）不匹配，已拒绝"
            )));
        }
        let download_url = validate_update_url(&raw_url, allow_loopback_http)?;
        let release_url = match obj.get("html_url").and_then(Value::as_str) {
            Some(u) if !u.trim().is_empty() => validate_update_url(u, allow_loopback_http)?,
            _ => DEFAULT_RELEASES_PAGE_URL.to_string(),
        };
        let notes = obj
            .get("body")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        let published_at = obj
            .get("published_at")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let inline_sha = parse_sha256sums_for_asset(&notes, &asset_name);

        return Ok(ReleaseInfo {
            version,
            published_at,
            notes,
            release_url,
            asset_name,
            download_url,
            expected_sha256: inline_sha,
            checksums_url,
            signature_url,
            signature_verified: false,
            size_bytes,
        });
    }

    Err(UpdateError::InvalidManifest(
        "无法识别的更新源格式（支持 GitHub Releases API 或 latest.json）".to_string(),
    ))
}

pub fn build_pre_update_backup_filename(
    from_version: &str,
    to_version: &str,
    unix_secs: u64,
) -> String {
    let sanitize = |s: &str| -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    format!(
        "pre-update-v{}-to-v{}-{unix_secs}.json",
        sanitize(from_version),
        sanitize(to_version)
    )
}

/// Retains the most recent `keep` automatic pre-update backup JSON files in `backups_dir`.
pub fn prune_old_backups(backups_dir: &Path, keep: usize) {
    let Ok(entries) = fs::read_dir(backups_dir) else {
        return;
    };
    let mut files: Vec<(String, std::path::PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("pre-update-") && name.ends_with(".json") {
                Some((name, e.path()))
            } else {
                None
            }
        })
        .collect();
    if files.len() <= keep {
        return;
    }
    // Filenames end with unix timestamp; sort by modified time with name tiebreaker, oldest first.
    files.sort_by_key(|(name, path)| {
        let mtime = fs::metadata(path)
            .and_then(|m| m.modified())
            .ok();
        (mtime, name.clone())
    });
    let remove_count = files.len().saturating_sub(keep);
    for (_, path) in files.into_iter().take(remove_count) {
        let _ = fs::remove_file(path);
    }
}

// ---------------------------------------------------------------------------
// Zero-dependency Pure-Rust RSA-PKCS#1 v1.5 SHA-256 Publisher Signature Verifier
// ---------------------------------------------------------------------------

const SHA256_DER_PREFIX: [u8; 19] = [
    0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01,
    0x05, 0x00, 0x04, 0x20,
];

fn decode_pem_spki(pem: &str) -> Result<Vec<u8>, UpdateError> {
    let mut b64 = String::new();
    let mut in_body = false;
    for line in pem.lines() {
        let t = line.trim();
        if t.starts_with("-----BEGIN PUBLIC KEY-----") {
            in_body = true;
            continue;
        }
        if t.starts_with("-----END PUBLIC KEY-----") {
            break;
        }
        if in_body {
            b64.push_str(t);
        }
    }
    if b64.is_empty() {
        return Err(UpdateError::InvalidSignature("公钥 PEM 格式无效".into()));
    }
    let mut out = Vec::with_capacity(b64.len() * 3 / 4);
    let mut buf: u32 = 0;
    let mut bits: u32 = 0;
    for b in b64.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\r' | b'\n' | b' ' | b'\t' => continue,
            _ => return Err(UpdateError::InvalidSignature("公钥 Base64 无效".into())),
        };
        buf = (buf << 6) | u32::from(val);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    Ok(out)
}

fn read_der_tlv(data: &[u8], expected_tag: u8) -> Result<(&[u8], &[u8]), UpdateError> {
    if data.len() < 2 || data[0] != expected_tag {
        return Err(UpdateError::InvalidSignature("公钥 DER 结构无效".into()));
    }
    let first = data[1];
    let (len, hdr_len) = if (first & 0x80) == 0 {
        (usize::from(first), 2usize)
    } else {
        let n_bytes = usize::from(first & 0x7F);
        if n_bytes == 0 || n_bytes > 4 || data.len() < 2 + n_bytes {
            return Err(UpdateError::InvalidSignature("公钥 DER 长度无效".into()));
        }
        let mut len = 0usize;
        for &b in &data[2..2 + n_bytes] {
            len = (len << 8) | usize::from(b);
        }
        (len, 2 + n_bytes)
    };
    if data.len() < hdr_len + len {
        return Err(UpdateError::InvalidSignature("公钥 DER 截断".into()));
    }
    Ok((&data[hdr_len..hdr_len + len], &data[hdr_len + len..]))
}

/// Extract `(modulus_be, exponent_be)` from an RSA SubjectPublicKeyInfo PEM string.
pub fn parse_rsa_public_key_pem(pem: &str) -> Result<(Vec<u8>, Vec<u8>), UpdateError> {
    let der = decode_pem_spki(pem)?;
    let (spki_body, _) = read_der_tlv(&der, 0x30)?;
    let (_alg_id, rest) = read_der_tlv(spki_body, 0x30)?;
    let (bit_str, _) = read_der_tlv(rest, 0x03)?;
    if bit_str.is_empty() || bit_str[0] != 0 {
        return Err(UpdateError::InvalidSignature("公钥 BIT STRING 无效".into()));
    }
    let (rsa_seq, _) = read_der_tlv(&bit_str[1..], 0x30)?;
    let (n_raw, rest2) = read_der_tlv(rsa_seq, 0x02)?;
    let (e_raw, _) = read_der_tlv(rest2, 0x02)?;
    let n: Vec<u8> = n_raw.iter().copied().skip_while(|&b| b == 0).collect();
    let e: Vec<u8> = e_raw.iter().copied().skip_while(|&b| b == 0).collect();
    if n.len() < 256 || e.is_empty() {
        return Err(UpdateError::InvalidSignature("RSA 公钥长度不足 2048 位".into()));
    }
    Ok((n, e))
}

#[derive(Clone, PartialEq, Eq)]
struct BigNat {
    // Little-endian base 2^32 limbs
    limbs: Vec<u32>,
}

impl BigNat {
    fn zero() -> Self {
        Self { limbs: Vec::new() }
    }

    fn one() -> Self {
        Self { limbs: vec![1] }
    }

    fn trim(&mut self) {
        while self.limbs.last() == Some(&0) {
            self.limbs.pop();
        }
    }

    fn from_be_bytes(bytes: &[u8]) -> Self {
        let mut limbs = Vec::with_capacity(bytes.len().div_ceil(4));
        let mut i = bytes.len();
        while i > 0 {
            let start = i.saturating_sub(4);
            let mut v = 0u32;
            for &b in &bytes[start..i] {
                v = (v << 8) | u32::from(b);
            }
            limbs.push(v);
            i = start;
        }
        let mut n = Self { limbs };
        n.trim();
        n
    }

    fn to_be_bytes_padded(&self, len: usize) -> Vec<u8> {
        let mut out = vec![0u8; len];
        for (idx, &limb) in self.limbs.iter().enumerate() {
            let be = limb.to_be_bytes();
            for (j, &byte) in be.iter().enumerate() {
                let byte_pos = idx * 4 + (3 - j);
                if byte_pos < len {
                    out[len - 1 - byte_pos] = byte;
                }
            }
        }
        out
    }

    fn cmp_mag(&self, other: &Self) -> Ordering {
        self.limbs.len().cmp(&other.limbs.len()).then_with(|| {
            for (a, b) in self.limbs.iter().rev().zip(other.limbs.iter().rev()) {
                match a.cmp(b) {
                    Ordering::Equal => continue,
                    non_eq => return non_eq,
                }
            }
            Ordering::Equal
        })
    }

    fn bit_len(&self) -> usize {
        match self.limbs.last() {
            None => 0,
            Some(&top) => (self.limbs.len() - 1) * 32 + (32 - top.leading_zeros() as usize),
        }
    }

    fn get_bit(&self, bit: usize) -> bool {
        let limb = bit / 32;
        if limb >= self.limbs.len() {
            return false;
        }
        ((self.limbs[limb] >> (bit % 32)) & 1) != 0
    }

    fn shl1_add_bit(&mut self, bit: bool) {
        let mut carry = u64::from(bit);
        for l in &mut self.limbs {
            let v = (u64::from(*l) << 1) | carry;
            *l = v as u32;
            carry = v >> 32;
        }
        if carry != 0 {
            self.limbs.push(carry as u32);
        }
    }

    fn sub_assign(&mut self, rhs: &Self) {
        let mut borrow: i64 = 0;
        for i in 0..self.limbs.len() {
            let a = i64::from(self.limbs[i]);
            let b = i64::from(*rhs.limbs.get(i).unwrap_or(&0));
            let mut diff = a - b - borrow;
            if diff < 0 {
                diff += 1i64 << 32;
                borrow = 1;
            } else {
                borrow = 0;
            }
            self.limbs[i] = diff as u32;
        }
        self.trim();
    }

    fn mul(&self, other: &Self) -> Self {
        if self.limbs.is_empty() || other.limbs.is_empty() {
            return Self::zero();
        }
        let mut out = vec![0u32; self.limbs.len() + other.limbs.len()];
        for (i, &a) in self.limbs.iter().enumerate() {
            let mut carry = 0u64;
            for (j, &b) in other.limbs.iter().enumerate() {
                let prod = u64::from(a) * u64::from(b) + u64::from(out[i + j]) + carry;
                out[i + j] = prod as u32;
                carry = prod >> 32;
            }
            out[i + other.limbs.len()] = carry as u32;
        }
        let mut r = Self { limbs: out };
        r.trim();
        r
    }

    fn rem(&self, modulus: &Self) -> Self {
        if self.cmp_mag(modulus) == Ordering::Less {
            return self.clone();
        }
        let mut rem = Self::zero();
        for bit in (0..self.bit_len()).rev() {
            rem.shl1_add_bit(self.get_bit(bit));
            if rem.cmp_mag(modulus) != Ordering::Less {
                rem.sub_assign(modulus);
            }
        }
        rem
    }

    fn modpow(&self, exp: &Self, modulus: &Self) -> Self {
        let mut result = Self::one();
        let mut base = self.rem(modulus);
        for bit in 0..exp.bit_len() {
            if exp.get_bit(bit) {
                result = result.mul(&base).rem(modulus);
            }
            if bit + 1 < exp.bit_len() {
                base = base.mul(&base).rem(modulus);
            }
        }
        result
    }
}

/// Verify an RSA-PKCS#1 v1.5 SHA-256 signature (`openssl dgst -sha256 -sign`) against an SPKI PEM public key.
pub fn verify_rsa_sha256_signature(
    message: &[u8],
    signature: &[u8],
    public_key_pem: &str,
) -> Result<(), UpdateError> {
    if signature.is_empty() {
        return Err(UpdateError::InvalidSignature("缺少发布者签名文件".into()));
    }
    let (n_bytes, e_bytes) = parse_rsa_public_key_pem(public_key_pem)?;
    let k = n_bytes.len();
    if signature.len() != k {
        return Err(UpdateError::InvalidSignature("签名长度与官方公钥不匹配".into()));
    }
    let n = BigNat::from_be_bytes(&n_bytes);
    let e = BigNat::from_be_bytes(&e_bytes);
    let s = BigNat::from_be_bytes(signature);
    if s.cmp_mag(&n) != Ordering::Less {
        return Err(UpdateError::InvalidSignature("签名数值超出公钥范围".into()));
    }
    let m = s.modpow(&e, &n);
    let em = m.to_be_bytes_padded(k);

    let digest = Sha256::digest(message);
    let t_len = SHA256_DER_PREFIX.len() + digest.len();
    if k < t_len + 11 {
        return Err(UpdateError::InvalidSignature("公钥长度异常".into()));
    }
    let mut expected = Vec::with_capacity(k);
    expected.push(0x00);
    expected.push(0x01);
    expected.resize(k - t_len - 1, 0xFF);
    expected.push(0x00);
    expected.extend_from_slice(&SHA256_DER_PREFIX);
    expected.extend_from_slice(&digest);

    // Constant-time compare
    let mut diff = 0u8;
    for (&a, &b) in em.iter().zip(expected.iter()) {
        diff |= a ^ b;
    }
    if diff != 0 {
        return Err(UpdateError::InvalidSignature(
            "数字签名校验未通过（非官方发布者签名或内容已被篡改）".into(),
        ));
    }
    Ok(())
}

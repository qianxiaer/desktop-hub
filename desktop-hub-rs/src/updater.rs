//! 检查更新与一键重启更新（GitHub Releases，模式复用 lite-office 已验证方案）：
//! - 主源 https://github.com/qianxiaer/desktop-hub/releases/latest/download/latest.json
//! - 严格 HTTPS / Host / 端口 / 路径与每一跳重定向白名单；资产 URL 必须绑定目标 Tag 与文件名
//! - 严格数值 SemVer（3/4 段）只升不降
//! - 流式下载限额 + SHA256SUMS.txt 强制校验 + Windows PE / VS_FIXEDFILEINFO 版本校验
//! - 后端下载会话制：界面只触发下载/应用，路径与哈希全由后端持有
//! - Windows 同目录原子换名热替换 + --wait-pid 协作退出与残留清理
//! - 资产分两类（asset_kind）：便携版 desktop-hub.exe 走热替换；
//!   NSIS 安装包 DesktopHub_<版本>_x64-setup.exe 走静默安装流程。
//!   装在 Program Files 或目录不可写时优先安装包，便携版优先热替换，不混用。
//!
//! 旧版本（0.1.0）没有更新机制，需手动下载一次带更新功能的版本，
//! 之后即可一键更新。

use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const GITHUB_HOST: &str = "github.com";
pub const GITHUB_DL_PREFIX: &str = "/qianxiaer/desktop-hub/releases/download/";
pub const GITHUB_LATEST_PREFIX: &str = "/qianxiaer/desktop-hub/releases/latest/download/";
pub const GITHUB_HTML_PREFIX: &str = "/qianxiaer/desktop-hub/releases/tag/";
/// GitHub Release 资产下载会 302 到带签名的资产域名，仅重定向跳允许这两个主机。
pub const GITHUB_ASSET_HOSTS: [&str; 2] = [
    "release-assets.githubusercontent.com",
    "objects.githubusercontent.com",
];
pub const UPDATE_LATEST_URL: &str =
    "https://github.com/qianxiaer/desktop-hub/releases/latest/download/latest.json";
pub const ASSET_NAME: &str = "desktop-hub.exe";

/// NSIS 安装包资产名（与 release.yml 生成名严格一致）。
pub fn installer_asset_name(version: &str) -> String {
    format!("DesktopHub_{version}_x64-setup.exe")
}

/// 更新资产分类：便携版走同目录热替换，安装包走静默安装，两条路不混。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetKind {
    Portable,
    Installer,
}

/// 按资产名分类。安装包名必须与目标版本严格匹配，防止拿旧版安装包
/// 或同名仿冒资产走安装流程。
pub fn classify_asset_name(name: &str, latest_version: &str) -> Option<AssetKind> {
    if name.eq_ignore_ascii_case(ASSET_NAME) {
        Some(AssetKind::Portable)
    } else if name == installer_asset_name(latest_version) {
        Some(AssetKind::Installer)
    } else {
        None
    }
}

/// 是否优先走安装包：已安装在 Program Files，或当前目录不可写无法热替换。
pub fn prefer_installer(installed: bool, dir_writable: bool) -> bool {
    installed || !dir_writable
}

/// 当前 exe 是否位于某个 Program Files 目录下（NSIS 默认安装位置）。
pub fn is_installed_path(exe: &Path, program_files_dirs: &[PathBuf]) -> bool {
    fn norm(p: &Path) -> String {
        p.to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_ascii_lowercase()
    }
    let exe_norm = norm(exe);
    program_files_dirs.iter().any(|dir| {
        let d = norm(dir);
        !d.is_empty() && exe_norm.starts_with(&format!("{d}\\"))
    })
}

fn program_files_dirs() -> Vec<PathBuf> {
    ["ProgramW6432", "PROGRAMFILES", "PROGRAMFILES(X86)"]
        .iter()
        .filter_map(|k| std::env::var_os(k))
        .map(PathBuf::from)
        .collect()
}

const MAX_MANIFEST_BYTES: u64 = 1024 * 1024; // 1 MiB
const MAX_SHA256SUMS_BYTES: u64 = 64 * 1024; // 64 KiB
const MAX_UPDATE_ASSET_BYTES: u64 = 128 * 1024 * 1024; // 128 MiB
const MAX_REDIRECTS: usize = 5;
const UPDATE_TMP_PREFIX: &str = ".desktop-hub-update-";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct ParsedVersion(pub u64, pub u64, pub u64, pub u64);

impl ParsedVersion {
    pub fn parse_plain(raw: &str) -> Result<Self, String> {
        let s = raw.trim();
        if s.is_empty() {
            return Err("版本号为空".to_string());
        }
        let parts: Vec<&str> = s.split('.').collect();
        if parts.len() != 3 && parts.len() != 4 {
            return Err(format!("版本号格式无效（仅支持 3 或 4 段数字）: {s}"));
        }
        let mut nums = [0u64; 4];
        for (i, part) in parts.iter().enumerate() {
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return Err(format!("版本号包含非法字符: {s}"));
            }
            nums[i] = part
                .parse::<u64>()
                .map_err(|_| format!("版本号数值溢出: {s}"))?;
        }
        Ok(Self(nums[0], nums[1], nums[2], nums[3]))
    }

    pub fn parse_tag(raw: &str) -> Result<Self, String> {
        let s = raw.trim();
        let plain = s.strip_prefix('v').unwrap_or(s);
        Self::parse_plain(plain)
    }

    pub fn canonical_string(self) -> String {
        if self.3 == 0 {
            format!("{}.{}.{}", self.0, self.1, self.2)
        } else {
            format!("{}.{}.{}.{}", self.0, self.1, self.2, self.3)
        }
    }
}

pub fn current_version() -> ParsedVersion {
    ParsedVersion::parse_plain(env!("CARGO_PKG_VERSION")).unwrap_or(ParsedVersion(0, 0, 0, 0))
}

#[derive(Debug, Deserialize)]
struct ReleaseManifest {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<ManifestAsset>,
}

#[derive(Debug, Deserialize)]
struct ManifestAsset {
    name: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    sha256: Option<String>,
    browser_download_url: String,
}

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    #[allow(dead_code)]
    pub html_url: Option<String>,
    pub current_version: String,
    pub latest_version: String,
    pub tag_name: String,
    pub notes: String,
    pub has_update: bool,
    #[allow(dead_code)]
    pub asset_name: String,
    pub asset_kind: AssetKind,
    pub asset_size: u64,
    pub asset_sha256: Option<String>,
    pub asset_url: String,
    pub sha256sums_url: String,
    pub can_hot_swap: bool,
    pub writable_reason: Option<String>,
}

fn percent_decode_once(input: &str) -> Result<String, String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err("URL 包含不完整的百分号编码".to_string());
            }
            let hi = (bytes[i + 1] as char)
                .to_digit(16)
                .ok_or_else(|| "URL 包含非法百分号编码".to_string())?;
            let lo = (bytes[i + 2] as char)
                .to_digit(16)
                .ok_or_else(|| "URL 包含非法百分号编码".to_string())?;
            out.push(((hi << 4) | lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| "URL 解码后不是有效 UTF-8".to_string())
}

/// 严格 URL 白名单校验（初始请求 URL）：
/// - 仅允许 https、443 端口、无 userinfo、无查询参数/锚点
/// - 主机必须是 github.com，路径以 allowed_prefix 开头
/// - 无 `..`、`.`、`\`、NUL 及编码斜杠/点穿越（含双重编码）
pub fn validate_update_url(raw: &str, allowed_prefix: &str) -> Result<url::Url, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("更新 URL 为空".to_string());
    }
    if trimmed
        .bytes()
        .any(|b| b == 0 || b == b'\\' || b < 0x20 || b == 0x7f)
    {
        return Err("更新 URL 包含非法字符".to_string());
    }
    // url 库会把 .. 规范化掉，须在解析前对原始串拦截穿越段
    if trimmed.contains("/../") || trimmed.ends_with("/..") || trimmed.contains("/./") {
        return Err("更新 URL 不允许路径穿越".to_string());
    }
    let parsed = url::Url::parse(trimmed).map_err(|e| format!("更新 URL 解析失败: {e}"))?;
    if parsed.scheme() != "https" {
        return Err("仅允许 HTTPS 更新地址".to_string());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("更新 URL 不允许包含认证信息".to_string());
    }
    if parsed.host_str() != Some(GITHUB_HOST) {
        return Err(format!("更新地址主机不在白名单内: {:?}", parsed.host_str()));
    }
    if parsed.port_or_known_default() != Some(443) || parsed.port().is_some_and(|p| p != 443) {
        return Err("更新地址仅允许 443 端口".to_string());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err("更新 URL 不允许包含查询参数或锚点".to_string());
    }

    let raw_path = parsed.path();
    let lower_path = raw_path.to_ascii_lowercase();
    for forbidden in ["%2e", "%2f", "%5c", "%00"] {
        if lower_path.contains(forbidden) {
            return Err("更新 URL 路径包含禁止的编码序列".to_string());
        }
    }
    if !raw_path.starts_with(allowed_prefix) {
        return Err(format!("更新 URL 路径超出允许范围: {raw_path}"));
    }

    let decoded = percent_decode_once(raw_path)?;
    if decoded.contains('\0') || decoded.contains('\\') || !decoded.starts_with(allowed_prefix) {
        return Err("更新 URL 解码后路径不合法".to_string());
    }
    if decoded.contains('%') {
        let double_lower = decoded.to_ascii_lowercase();
        for forbidden in ["%2e", "%2f", "%5c", "%00"] {
            if double_lower.contains(forbidden) {
                return Err("更新 URL 包含双重编码穿越序列".to_string());
            }
        }
    }
    for seg in decoded.split('/') {
        if seg == ".." || seg == "." {
            return Err("更新 URL 不允许路径穿越".to_string());
        }
    }
    Ok(parsed)
}

/// 校验资产 URL 精确绑定 `<prefix><tag>/<filename>`，防止拿旧 Tag 的
/// exe + 旧 SHA256SUMS 拼出降级包。
pub fn validate_asset_url(raw: &str, tag_name: &str, file_name: &str) -> Result<url::Url, String> {
    let parsed = validate_update_url(raw, GITHUB_DL_PREFIX)?;
    let expected_path = format!("{GITHUB_DL_PREFIX}{tag_name}/{file_name}");
    if parsed.path() != expected_path {
        return Err(format!(
            "更新资产 URL 与目标版本/文件名不绑定: {}（期望 {}）",
            parsed.path(),
            expected_path
        ));
    }
    Ok(parsed)
}

/// 每一跳重定向校验：只允许
/// - github.com 本仓下载/latest 前缀（无查询参数），或
/// - GitHub 资产域名（https/443，允许签名查询参数，路径无穿越、无 userinfo）。
pub fn validate_redirect_url(raw: &str) -> Result<(), String> {
    let trimmed = raw.trim();
    if trimmed
        .bytes()
        .any(|b| b == 0 || b == b'\\' || b < 0x20 || b == 0x7f)
    {
        return Err("重定向 URL 包含非法字符".to_string());
    }
    if trimmed.contains("/../") || trimmed.ends_with("/..") || trimmed.contains("/./") {
        return Err("重定向不允许路径穿越".to_string());
    }
    let parsed = url::Url::parse(trimmed).map_err(|e| format!("重定向 URL 解析失败: {e}"))?;
    if parsed.scheme() != "https" {
        return Err("仅允许 HTTPS 重定向".to_string());
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("重定向 URL 不允许包含认证信息".to_string());
    }
    if parsed.port_or_known_default() != Some(443) || parsed.port().is_some_and(|p| p != 443) {
        return Err("重定向仅允许 443 端口".to_string());
    }
    match parsed.host_str() {
        Some(GITHUB_HOST) => validate_update_url(trimmed, GITHUB_DL_PREFIX)
            .or_else(|_| validate_update_url(trimmed, GITHUB_LATEST_PREFIX))
            .map(|_| ()),
        Some(host) if GITHUB_ASSET_HOSTS.contains(&host) => {
            let lower_path = parsed.path().to_ascii_lowercase();
            for forbidden in ["%2e", "%2f", "%5c", "%00"] {
                if lower_path.contains(forbidden) {
                    return Err("重定向路径包含禁止的编码序列".to_string());
                }
            }
            let decoded = percent_decode_once(parsed.path())?;
            if decoded.contains('\0') || decoded.contains('\\') {
                return Err("重定向解码后路径不合法".to_string());
            }
            for seg in decoded.split('/') {
                if seg == ".." || seg == "." {
                    return Err("重定向不允许路径穿越".to_string());
                }
            }
            if parsed.fragment().is_some() {
                return Err("重定向 URL 不允许包含锚点".to_string());
            }
            Ok(())
        }
        other => Err(format!("重定向主机不在白名单内: {other:?}")),
    }
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn normalize_sha256(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if !is_valid_sha256_hex(&trimmed) {
        return Err(format!("SHA-256 摘要格式无效: {}", raw.trim()));
    }
    Ok(trimmed)
}

/// 解析 SHA256SUMS.txt，支持 `<hash>  <name>`、`<hash> *<name>` 及 `./<name>` 前缀。
pub fn parse_sha256sums(content: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in content.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, |c: char| c.is_ascii_whitespace());
        let Some(hash_raw) = parts.next() else {
            continue;
        };
        let Some(rest) = parts.next() else { continue };
        let hash = hash_raw.trim().to_ascii_lowercase();
        if !is_valid_sha256_hex(&hash) {
            continue;
        }
        let mut name = rest.trim();
        if let Some(stripped) = name.strip_prefix('*') {
            name = stripped.trim();
        }
        if let Some(stripped) = name.strip_prefix("./") {
            name = stripped;
        }
        if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
            continue;
        }
        map.insert(name.to_string(), hash);
    }
    map
}

fn is_safe_asset_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains("..")
        && !name.contains('\0')
        && !name.contains(':')
        && !name.ends_with('.')
        && !name.ends_with(' ')
}

fn parse_windows_proxy_server(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let normalize = |val: &str, default_scheme: &str| -> Option<String> {
        let v = val.trim();
        if v.is_empty() {
            return None;
        }
        if v.contains("://") {
            Some(v.to_string())
        } else {
            Some(format!("{default_scheme}://{v}"))
        }
    };

    if trimmed.contains('=') {
        let mut https_val = None;
        let mut http_val = None;
        let mut socks_val = None;
        for part in trimmed.split(';').flat_map(|s| s.split_whitespace()) {
            let Some((k, v)) = part.split_once('=') else {
                continue;
            };
            let key = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if val.is_empty() {
                continue;
            }
            match key.as_str() {
                "https" if https_val.is_none() => https_val = Some(val),
                "http" if http_val.is_none() => http_val = Some(val),
                "socks" | "socks5" | "socks4" if socks_val.is_none() => socks_val = Some(val),
                _ => {}
            }
        }
        if let Some(v) = https_val {
            return normalize(v, "http");
        }
        if let Some(v) = http_val {
            return normalize(v, "http");
        }
        if let Some(v) = socks_val {
            return normalize(v, "socks5");
        }
        return None;
    }

    normalize(trimmed, "http")
}

fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p = pattern.as_bytes();
    let t = text.as_bytes();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi = None;
    let mut star_ti = 0usize;

    while ti < t.len() {
        if pi < p.len() && p[pi] == t[ti] {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == b'*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == b'*' {
        pi += 1;
    }
    pi == p.len()
}

fn proxy_override_bypasses_host(override_str: &str, host: &str) -> bool {
    let host_lower = host.trim().to_ascii_lowercase();
    if host_lower.is_empty() {
        return false;
    }
    for raw_entry in override_str.split([';', ',']) {
        let mut rule = raw_entry.trim();
        if rule.is_empty() || rule.eq_ignore_ascii_case("<local>") {
            continue;
        }
        if let Some((h, port)) = rule.rsplit_once(':') {
            if !h.contains(':') && !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
                rule = h;
            }
        }
        let rule_lower = rule.to_ascii_lowercase();
        if rule_lower == "*" || wildcard_match(&rule_lower, &host_lower) {
            return true;
        }
    }
    false
}

#[cfg(windows)]
fn read_win_internet_settings_proxy() -> Option<ureq::Proxy> {
    use windows::core::PCWSTR;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
        REG_DWORD, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    };

    const SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";
    let w_subkey: Vec<u16> = SUBKEY.encode_utf16().chain(std::iter::once(0)).collect();

    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(w_subkey.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return None;
        }

        let read_dword = |name: &str| -> Option<u32> {
            let w_name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let mut val_type = REG_VALUE_TYPE::default();
            let mut data: u32 = 0;
            let mut byte_len = std::mem::size_of::<u32>() as u32;
            let res = RegQueryValueExW(
                hkey,
                PCWSTR(w_name.as_ptr()),
                None,
                Some(&mut val_type),
                Some(&mut data as *mut u32 as *mut u8),
                Some(&mut byte_len),
            );
            if res.is_ok() && val_type == REG_DWORD && byte_len == std::mem::size_of::<u32>() as u32
            {
                Some(data)
            } else {
                None
            }
        };

        let read_string = |name: &str| -> Option<String> {
            let w_name: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
            let mut val_type = REG_VALUE_TYPE::default();
            let mut byte_len: u32 = 0;
            if RegQueryValueExW(
                hkey,
                PCWSTR(w_name.as_ptr()),
                None,
                Some(&mut val_type),
                None,
                Some(&mut byte_len),
            )
            .is_err()
                || byte_len == 0
                || (val_type != REG_SZ && val_type != REG_EXPAND_SZ)
            {
                return None;
            }
            let u16_len = (byte_len as usize).div_ceil(2);
            let mut buf = vec![0u16; u16_len];
            let mut actual_len = (buf.len() * 2) as u32;
            if RegQueryValueExW(
                hkey,
                PCWSTR(w_name.as_ptr()),
                None,
                Some(&mut val_type),
                Some(buf.as_mut_ptr() as *mut u8),
                Some(&mut actual_len),
            )
            .is_err()
            {
                return None;
            }
            let char_len = (actual_len as usize / 2).min(buf.len());
            let slice = &buf[..char_len];
            let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
            Some(String::from_utf16_lossy(&slice[..end]))
        };

        let result = (|| {
            if read_dword("ProxyEnable").unwrap_or(0) != 1 {
                return None;
            }
            if let Some(ov) = read_string("ProxyOverride") {
                if proxy_override_bypasses_host(&ov, GITHUB_HOST) {
                    return None;
                }
            }
            let raw_server = read_string("ProxyServer")?;
            let proxy_url = parse_windows_proxy_server(&raw_server)?;
            ureq::Proxy::new(&proxy_url).ok()
        })();

        let _ = RegCloseKey(hkey);
        result
    }
}

#[cfg(not(windows))]
fn read_win_internet_settings_proxy() -> Option<ureq::Proxy> {
    None
}

fn resolve_system_proxy() -> Option<ureq::Proxy> {
    if let Some(p) = ureq::Proxy::try_from_env() {
        return Some(p);
    }
    read_win_internet_settings_proxy()
}

fn proxy_display_label(proxy: &ureq::Proxy) -> String {
    format!("{}:{}", proxy.host(), proxy.port())
}

fn format_error_chain(err: &dyn std::error::Error) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut cur: Option<&dyn std::error::Error> = Some(err);
    while let Some(e) = cur {
        let msg = e.to_string();
        if !msg.is_empty() && parts.last() != Some(&msg) {
            parts.push(msg);
        }
        cur = e.source();
    }
    parts.join(" -> ")
}

fn format_proxy_suffix(proxy_label: Option<&str>) -> String {
    proxy_label
        .map(|p| format!("（系统代理 {p}）"))
        .unwrap_or_default()
}

fn build_agent() -> (ureq::Agent, Option<String>) {
    let proxy = resolve_system_proxy();
    let proxy_label = proxy.as_ref().map(proxy_display_label);
    let config = ureq::config::Config::builder()
        .proxy(proxy)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_per_read(Some(Duration::from_secs(30)))
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::NativeTls)
                .build(),
        )
        .build();
    (config.new_agent(), proxy_label)
}

/// 发起 GET 并手动逐跳校验重定向，返回最终响应（调用方负责限额读取 body）。
fn http_get_following(
    agent: &ureq::Agent,
    initial_url: &str,
    what: &str,
    proxy_label: Option<&str>,
) -> Result<ureq::http::Response<ureq::Body>, String> {
    let mut current = initial_url.to_string();
    for hop in 0..=MAX_REDIRECTS {
        let resp = agent
            .get(&current)
            .header("Cache-Control", "no-store")
            .header(
                "User-Agent",
                concat!("DesktopHub/", env!("CARGO_PKG_VERSION")),
            )
            .call()
            .map_err(|e| {
                format!(
                    "请求{what}失败: {}{}",
                    format_error_chain(&e),
                    format_proxy_suffix(proxy_label)
                )
            })?;
        let status = resp.status().as_u16();
        if (300..400).contains(&status) {
            if hop == MAX_REDIRECTS {
                return Err(format!("获取{what}失败：重定向次数过多"));
            }
            let location = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| format!("获取{what}失败：重定向缺少 Location"))?
                .to_string();
            // 相对重定向按当前 URL 解析后再校验
            let base = url::Url::parse(&current).map_err(|e| format!("更新 URL 解析失败: {e}"))?;
            let next = base
                .join(&location)
                .map_err(|e| format!("重定向 URL 解析失败: {e}"))?;
            validate_redirect_url(next.as_str())?;
            current = next.to_string();
            continue;
        }
        if !(200..300).contains(&status) {
            return Err(format!("获取{what}失败（HTTP {status}）"));
        }
        let is_html = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(|ct| ct.to_ascii_lowercase().contains("text/html"))
            .unwrap_or(false);
        if is_html {
            return Err(format!("获取{what}失败：服务器返回了网页而非预期文件"));
        }
        return Ok(resp);
    }
    Err(format!("获取{what}失败：重定向次数过多"))
}

fn fetch_bytes_limited(url: &str, limit: u64, what: &str) -> Result<Vec<u8>, String> {
    let (agent, proxy_label) = build_agent();
    let mut resp = http_get_following(&agent, url, what, proxy_label.as_deref())?;
    if let Some(len) = resp.body_mut().content_length() {
        if len > limit {
            return Err(format!("{what}超出大小上限（{len} 字节）"));
        }
    }
    let mut reader = resp.body_mut().as_reader();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 64 * 1024];
    loop {
        let n = reader.read(&mut chunk).map_err(|e| {
            format!(
                "读取{what}失败: {}{}",
                format_error_chain(&e),
                format_proxy_suffix(proxy_label.as_deref())
            )
        })?;
        if n == 0 {
            break;
        }
        if (buf.len() as u64).saturating_add(n as u64) > limit {
            return Err(format!("{what}超出大小上限（{limit} 字节）"));
        }
        buf.extend_from_slice(&chunk[..n]);
    }
    Ok(buf)
}

fn sha256_of_file(path: &Path) -> Result<(String, u64), String> {
    let mut file = File::open(path).map_err(|e| format!("打开更新文件失败: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取更新文件失败: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(n as u64);
        if total > MAX_UPDATE_ASSET_BYTES {
            return Err("更新文件超出大小上限".to_string());
        }
    }
    Ok((format!("{:x}", hasher.finalize()), total))
}

fn read_u16_le(data: &[u8], off: usize) -> Option<u16> {
    let b = data.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

fn read_u32_le(data: &[u8], off: usize) -> Option<u32> {
    let b = data.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

struct PeSection {
    virtual_address: u32,
    virtual_size: u32,
    raw_offset: u32,
    raw_size: u32,
}

fn rva_to_offset(rva: u32, sections: &[PeSection]) -> Option<usize> {
    for s in sections {
        let span = s.virtual_size.max(s.raw_size);
        if rva >= s.virtual_address {
            let delta = rva - s.virtual_address;
            if delta < span && delta < s.raw_size {
                return s.raw_offset.checked_add(delta).map(|v| v as usize);
            }
        }
    }
    None
}

/// 纯 Rust 校验 Windows PE 文件头及内嵌 RT_VERSION (VS_FIXEDFILEINFO) 文件版本号。
pub fn verify_pe_bytes_version(data: &[u8], expected: ParsedVersion) -> Result<(), String> {
    if data.len() < 64 || &data[0..2] != b"MZ" {
        return Err("更新包不是有效的 Windows 可执行文件（缺少 MZ 头）".to_string());
    }
    let pe_offset = read_u32_le(data, 0x3C).ok_or_else(|| "PE 头偏移无效".to_string())? as usize;
    if pe_offset < 64 || data.get(pe_offset..pe_offset.saturating_add(4)) != Some(b"PE\0\0") {
        return Err("更新包不是有效的 Windows PE 文件（缺少 PE 签名）".to_string());
    }

    let coff_off = pe_offset + 4;
    let machine = read_u16_le(data, coff_off).ok_or_else(|| "COFF 头不完整".to_string())?;
    if machine != 0x8664 && machine != 0x014C {
        return Err(format!("不支持的 PE 目标架构: 0x{machine:04x}"));
    }
    let num_sections =
        read_u16_le(data, coff_off + 2).ok_or_else(|| "COFF 节数量缺失".to_string())? as usize;
    if num_sections == 0 || num_sections > 96 {
        return Err("PE 节数量异常".to_string());
    }
    let opt_hdr_size =
        read_u16_le(data, coff_off + 16).ok_or_else(|| "COFF 可选头大小缺失".to_string())? as usize;

    let opt_off = coff_off + 20;
    let opt_end = opt_off
        .checked_add(opt_hdr_size)
        .ok_or_else(|| "PE 可选头溢出".to_string())?;
    if opt_end > data.len() {
        return Err("PE 可选头超出文件边界".to_string());
    }

    let opt_magic = read_u16_le(data, opt_off).ok_or_else(|| "PE 可选头魔数缺失".to_string())?;
    let (data_dir_off, num_rva_off) = match opt_magic {
        0x20B => (opt_off + 112, opt_off + 108), // PE32+
        0x10B => (opt_off + 96, opt_off + 92),   // PE32
        _ => {
            return Err(format!(
                "不支持的 PE Optional Header 魔数: 0x{opt_magic:04x}"
            ))
        }
    };
    if num_rva_off + 4 > opt_end {
        return Err("PE DataDirectory 计数越界".to_string());
    }
    let num_rva = read_u32_le(data, num_rva_off).unwrap_or(0) as usize;
    if num_rva <= 2 {
        return Err("PE 文件缺少资源表（无法校验版本号）".to_string());
    }
    let rsrc_dir_entry_off = data_dir_off + 2 * 8;
    if rsrc_dir_entry_off + 8 > opt_end {
        return Err("PE 资源表目录项越界".to_string());
    }
    let rsrc_rva = read_u32_le(data, rsrc_dir_entry_off).unwrap_or(0);
    let rsrc_size = read_u32_le(data, rsrc_dir_entry_off + 4).unwrap_or(0);
    if rsrc_rva == 0 || rsrc_size == 0 {
        return Err("PE 文件不包含资源表（缺少版本信息）".to_string());
    }

    let mut sections = Vec::with_capacity(num_sections);
    for i in 0..num_sections {
        let s_off = opt_end + i * 40;
        if s_off + 40 > data.len() {
            return Err("PE 节表越界".to_string());
        }
        sections.push(PeSection {
            virtual_size: read_u32_le(data, s_off + 8).unwrap_or(0),
            virtual_address: read_u32_le(data, s_off + 12).unwrap_or(0),
            raw_size: read_u32_le(data, s_off + 16).unwrap_or(0),
            raw_offset: read_u32_le(data, s_off + 20).unwrap_or(0),
        });
    }

    let rsrc_base = rva_to_offset(rsrc_rva, &sections)
        .ok_or_else(|| "无法映射 PE 资源表文件偏移".to_string())?;

    let dir_entries = |dir_rel: usize| -> Result<Vec<(u32, u32)>, String> {
        let abs = rsrc_base
            .checked_add(dir_rel)
            .ok_or_else(|| "资源目录偏移溢出".to_string())?;
        let named = read_u16_le(data, abs + 12).ok_or_else(|| "资源目录越界".to_string())? as usize;
        let ids = read_u16_le(data, abs + 14).ok_or_else(|| "资源目录越界".to_string())? as usize;
        let total = named.saturating_add(ids).min(256);
        let mut out = Vec::with_capacity(total);
        for i in 0..total {
            let e_off = abs + 16 + i * 8;
            let name_or_id = read_u32_le(data, e_off).ok_or_else(|| "资源项越界".to_string())?;
            let off_to_data =
                read_u32_le(data, e_off + 4).ok_or_else(|| "资源项越界".to_string())?;
            out.push((name_or_id, off_to_data));
        }
        Ok(out)
    };

    const RT_VERSION: u32 = 16;
    let type_entries = dir_entries(0)?;
    let (_, ver_sub_raw) = type_entries
        .into_iter()
        .find(|(id, off)| *id == RT_VERSION && (*off & 0x8000_0000) != 0)
        .ok_or_else(|| "PE 文件缺少 RT_VERSION 版本资源".to_string())?;

    let name_entries = dir_entries((ver_sub_raw & 0x7FFF_FFFF) as usize)?;
    let (_, lang_sub_raw) = name_entries
        .into_iter()
        .find(|(_, off)| (*off & 0x8000_0000) != 0)
        .ok_or_else(|| "RT_VERSION 资源条目缺失".to_string())?;

    let lang_entries = dir_entries((lang_sub_raw & 0x7FFF_FFFF) as usize)?;
    let (_, data_entry_rel) = lang_entries
        .into_iter()
        .find(|(_, off)| (*off & 0x8000_0000) == 0)
        .ok_or_else(|| "RT_VERSION 语言条目缺失".to_string())?;

    let de_abs = rsrc_base
        .checked_add(data_entry_rel as usize)
        .ok_or_else(|| "资源数据项偏移溢出".to_string())?;
    let ver_data_rva = read_u32_le(data, de_abs).ok_or_else(|| "版本资源 RVA 缺失".to_string())?;
    let ver_data_size =
        read_u32_le(data, de_abs + 4).ok_or_else(|| "版本资源长度缺失".to_string())? as usize;
    if !(52..=1024 * 1024).contains(&ver_data_size) {
        return Err("版本资源长度异常".to_string());
    }
    let ver_data_off = rva_to_offset(ver_data_rva, &sections)
        .ok_or_else(|| "无法映射版本资源文件偏移".to_string())?;
    let ver_end = ver_data_off
        .checked_add(ver_data_size)
        .ok_or_else(|| "版本资源范围溢出".to_string())?;
    let ver_slice = data
        .get(ver_data_off..ver_end)
        .ok_or_else(|| "版本资源超出文件边界".to_string())?;

    const VS_FFI_SIGNATURE: u32 = 0xFEEF_04BD;
    let mut found_ver = None;
    let mut off = 0usize;
    while off + 52 <= ver_slice.len() {
        if read_u32_le(ver_slice, off) == Some(VS_FFI_SIGNATURE) {
            let file_ver_ms = read_u32_le(ver_slice, off + 8).unwrap_or(0);
            let file_ver_ls = read_u32_le(ver_slice, off + 12).unwrap_or(0);
            found_ver = Some(ParsedVersion(
                (file_ver_ms >> 16) as u64,
                (file_ver_ms & 0xFFFF) as u64,
                (file_ver_ls >> 16) as u64,
                (file_ver_ls & 0xFFFF) as u64,
            ));
            break;
        }
        off += 4;
    }

    let actual = found_ver.ok_or_else(|| "PE 版本资源中未找到 VS_FIXEDFILEINFO".to_string())?;
    if actual != expected {
        return Err(format!(
            "下载的可执行文件版本不匹配：期望 {}，实际嵌入 {}",
            expected.canonical_string(),
            actual.canonical_string()
        ));
    }
    Ok(())
}

pub fn verify_pe_file_and_version(path: &Path, expected: ParsedVersion) -> Result<(), String> {
    let meta = fs::metadata(path).map_err(|e| format!("读取更新文件元数据失败: {e}"))?;
    if meta.len() > MAX_UPDATE_ASSET_BYTES {
        return Err("更新文件超出大小上限".to_string());
    }
    let bytes = fs::read(path).map_err(|e| format!("读取更新文件失败: {e}"))?;
    verify_pe_bytes_version(&bytes, expected)
}

fn probe_dir_writable(dir: &Path) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("目标目录不存在: {}", dir.display()));
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let probe_path = dir.join(format!(
        "{UPDATE_TMP_PREFIX}probe-{}-{stamp}.tmp",
        std::process::id()
    ));
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe_path)
        .map_err(|e| {
            format!("当前程序所在目录不可写（{e}），请把程序移到可写目录后重试，或手动下载新版覆盖")
        })?;
    drop(file);
    let _ = fs::remove_file(&probe_path);
    Ok(())
}

fn current_exe_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| format!("获取当前程序路径失败: {e}"))?;
    if !exe.is_file() {
        return Err("当前程序路径不是有效文件".to_string());
    }
    Ok(exe)
}

fn old_backup_path(current_exe: &Path) -> PathBuf {
    let name = current_exe
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(ASSET_NAME);
    current_exe.with_file_name(format!("{name}.old"))
}

/// 检查更新（阻塞网络调用，须在后台线程执行）。
pub fn check_for_updates() -> Result<UpdateInfo, String> {
    let current_ver = current_version();
    validate_update_url(UPDATE_LATEST_URL, GITHUB_LATEST_PREFIX)?;
    let bytes = fetch_bytes_limited(
        UPDATE_LATEST_URL,
        MAX_MANIFEST_BYTES,
        "更新清单 latest.json",
    )?;
    let manifest: ReleaseManifest =
        serde_json::from_slice(&bytes).map_err(|e| format!("解析 latest.json 失败: {e}"))?;
    if manifest.draft || manifest.prerelease {
        return Err("更新清单为草稿/预发布，已忽略".to_string());
    }
    let latest_ver = ParsedVersion::parse_tag(&manifest.tag_name)?;

    let html_url = manifest
        .html_url
        .as_deref()
        .and_then(|u| validate_update_url(u, GITHUB_HTML_PREFIX).ok())
        .map(|u| u.to_string());

    let mut sha256sums_url: Option<String> = None;
    let mut portable: Option<UpdateInfo> = None;
    let mut installer: Option<UpdateInfo> = None;
    for a in &manifest.assets {
        if !is_safe_asset_name(&a.name) {
            continue;
        }
        let Ok(validated) =
            validate_asset_url(&a.browser_download_url, &manifest.tag_name, &a.name)
        else {
            continue;
        };
        if a.name.eq_ignore_ascii_case("SHA256SUMS.txt") {
            sha256sums_url = Some(validated.to_string());
            continue;
        }
        let Some(kind) = classify_asset_name(&a.name, &latest_ver.canonical_string()) else {
            continue;
        };
        if a.size > MAX_UPDATE_ASSET_BYTES {
            continue;
        }
        let info = UpdateInfo {
            current_version: current_ver.canonical_string(),
            latest_version: latest_ver.canonical_string(),
            tag_name: manifest.tag_name.clone(),
            notes: manifest.body.clone().unwrap_or_default(),
            html_url: html_url.clone(),
            has_update: latest_ver > current_ver,
            asset_name: a.name.clone(),
            asset_kind: kind,
            asset_size: a.size,
            asset_sha256: a.sha256.as_deref().and_then(|s| normalize_sha256(s).ok()),
            asset_url: validated.to_string(),
            sha256sums_url: String::new(),
            can_hot_swap: false,
            writable_reason: None,
        };
        match kind {
            AssetKind::Portable => portable = Some(info),
            AssetKind::Installer => installer = Some(info),
        }
    }

    // 先判断当前形态再选资产：安装版/不可写目录走安装包，便携版走热替换；
    // 首选资产缺失时回退另一类，都没有才拒绝。
    let exe_path = current_exe_path().ok();
    let installed = exe_path
        .as_deref()
        .map(|p| is_installed_path(p, &program_files_dirs()))
        .unwrap_or(false);
    let writable = exe_path
        .as_deref()
        .and_then(|p| p.parent())
        .map(|dir| probe_dir_writable(dir).map_err(|e| e.to_string()))
        .unwrap_or_else(|| Err("无法定位当前程序所在目录".to_string()));
    let dir_writable = writable.is_ok();

    let chosen = if prefer_installer(installed, dir_writable) {
        installer.or(portable)
    } else {
        portable.or(installer)
    };
    let mut info = chosen.ok_or_else(|| {
        format!(
            "最新版 {} 的发布资产中没有 {ASSET_NAME} 或 {}，请到 GitHub 手动下载",
            latest_ver.canonical_string(),
            installer_asset_name(&latest_ver.canonical_string())
        )
    })?;
    info.sha256sums_url = sha256sums_url
        .ok_or_else(|| "最新版发布资产缺少 SHA256SUMS.txt，已拒绝自动更新".to_string())?;
    let _ = manifest.name;

    info.can_hot_swap = info.asset_kind == AssetKind::Portable && dir_writable;
    if let Err(reason) = writable {
        info.writable_reason = Some(reason);
    }
    Ok(info)
}

/// 后端下载会话：下载校验通过后由后端持有暂存路径/目标版本/摘要，
/// 界面 apply 时不传路径与哈希，避免被篡改时替换任意文件。
#[derive(Debug, Clone)]
pub struct StagedSession {
    pub id: String,
    asset_kind: AssetKind,
    staged_path: PathBuf,
    target_version: ParsedVersion,
    sha256: String,
    size: u64,
}

pub struct UpdaterState {
    downloading: AtomicBool,
    session: Mutex<Option<StagedSession>>,
    counter: AtomicU64,
}

impl UpdaterState {
    pub fn new() -> Self {
        Self {
            downloading: AtomicBool::new(false),
            session: Mutex::new(None),
            counter: AtomicU64::new(0),
        }
    }
}

impl Default for UpdaterState {
    fn default() -> Self {
        Self::new()
    }
}

/// 下载并校验更新（阻塞，须在后台线程执行）。progress 回调 (已下载, 总大小)。
pub fn download_update(
    state: &UpdaterState,
    info: &UpdateInfo,
    mut progress: impl FnMut(u64, u64),
) -> Result<StagedSession, String> {
    if state
        .downloading
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("正在下载更新，请稍候".to_string());
    }
    let result = download_update_inner(state, info, &mut progress);
    state.downloading.store(false, Ordering::SeqCst);
    result
}

fn download_update_inner(
    state: &UpdaterState,
    info: &UpdateInfo,
    progress: &mut impl FnMut(u64, u64),
) -> Result<StagedSession, String> {
    let target_ver = ParsedVersion::parse_tag(&info.tag_name)?;
    if target_ver <= current_version() {
        return Err("禁止降级或同版本更新".to_string());
    }
    // 重新校验 URL 绑定，不信任界面层传入的字符串
    validate_asset_url(&info.asset_url, &info.tag_name, &info.asset_name)?;
    validate_asset_url(&info.sha256sums_url, &info.tag_name, "SHA256SUMS.txt")?;

    let sums_bytes =
        fetch_bytes_limited(&info.sha256sums_url, MAX_SHA256SUMS_BYTES, "SHA256SUMS.txt")?;
    let sums_text =
        String::from_utf8(sums_bytes).map_err(|_| "SHA256SUMS.txt 不是有效 UTF-8".to_string())?;
    let sums = parse_sha256sums(&sums_text);
    let expected_hash = sums
        .get(&info.asset_name)
        .cloned()
        .ok_or_else(|| format!("SHA256SUMS.txt 中没有 {} 的校验值", info.asset_name))?;
    if let Some(manifest_hash) = &info.asset_sha256 {
        if *manifest_hash != expected_hash {
            return Err("更新清单与 SHA256SUMS.txt 的校验值不一致，已拒绝".to_string());
        }
    }

    // 便携版暂存到当前 exe 同目录（热替换要求）；安装包暂存到系统临时目录，
    // 安装目录不可写也不影响下载，静默安装时由安装包提权写入。
    let staged_dir = match info.asset_kind {
        AssetKind::Portable => {
            let exe = current_exe_path()?;
            let exe_dir = exe
                .parent()
                .ok_or_else(|| "无法定位当前程序所在目录".to_string())?
                .to_path_buf();
            probe_dir_writable(&exe_dir)?;
            exe_dir
        }
        AssetKind::Installer => std::env::temp_dir(),
    };

    let seq = state.counter.fetch_add(1, Ordering::SeqCst);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staged_ext = match info.asset_kind {
        AssetKind::Portable => "tmp",
        AssetKind::Installer => "exe",
    };
    let staged_path = staged_dir.join(format!(
        "{UPDATE_TMP_PREFIX}{}-{seq}-{stamp}.{staged_ext}",
        std::process::id()
    ));

    let download_result = (|| -> Result<(String, u64), String> {
        let (agent, proxy_label) = build_agent();
        let mut resp = http_get_following(&agent, &info.asset_url, "更新包", proxy_label.as_deref())?;
        let total = resp.body_mut().content_length().unwrap_or(info.asset_size);
        if total > MAX_UPDATE_ASSET_BYTES {
            return Err("更新包超出大小上限".to_string());
        }
        let mut reader = resp.body_mut().as_reader();
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staged_path)
            .map_err(|e| format!("创建更新暂存文件失败: {e}"))?;
        let mut hasher = Sha256::new();
        let mut downloaded = 0u64;
        let mut chunk = [0u8; 64 * 1024];
        loop {
            let n = reader.read(&mut chunk).map_err(|e| {
                format!(
                    "下载更新包失败: {}{}",
                    format_error_chain(&e),
                    format_proxy_suffix(proxy_label.as_deref())
                )
            })?;
            if n == 0 {
                break;
            }
            downloaded = downloaded.saturating_add(n as u64);
            if downloaded > MAX_UPDATE_ASSET_BYTES {
                return Err("更新包超出大小上限".to_string());
            }
            hasher.update(&chunk[..n]);
            file.write_all(&chunk[..n])
                .map_err(|e| format!("写入更新暂存文件失败: {e}"))?;
            progress(downloaded, total);
        }
        file.sync_all()
            .map_err(|e| format!("同步更新暂存文件失败: {e}"))?;
        Ok((format!("{:x}", hasher.finalize()), downloaded))
    })();

    let (actual_hash, size) = match download_result {
        Ok(v) => v,
        Err(e) => {
            let _ = fs::remove_file(&staged_path);
            return Err(e);
        }
    };
    if actual_hash != expected_hash {
        let _ = fs::remove_file(&staged_path);
        return Err("更新包 SHA-256 校验未通过，已删除并拒绝安装".to_string());
    }
    if info.asset_size > 0 && size != info.asset_size {
        let _ = fs::remove_file(&staged_path);
        return Err("更新包大小与清单不一致，已拒绝安装".to_string());
    }
    if let Err(e) = verify_pe_file_and_version(&staged_path, target_ver) {
        let _ = fs::remove_file(&staged_path);
        return Err(e);
    }

    let session = StagedSession {
        id: format!("{}-{seq}-{stamp}", std::process::id()),
        asset_kind: info.asset_kind,
        staged_path,
        target_version: target_ver,
        sha256: actual_hash,
        size,
    };
    let mut slot = state
        .session
        .lock()
        .map_err(|_| "更新会话状态异常，请重新下载更新".to_string())?;
    if let Some(old) = slot.replace(session.clone()) {
        let _ = fs::remove_file(&old.staged_path);
    }
    Ok(session)
}

/// 应用已下载更新并重启：二次校验后同目录换名热替换，拉起新进程后退出当前进程。
/// 成功时本函数不返回（直接退出进程）；返回 Err 表示未替换或已回滚。
pub fn apply_update_and_restart(state: &UpdaterState, session_id: &str) -> Result<(), String> {
    if cfg!(debug_assertions) {
        return Err(
            "当前为开发调试构建（debug），已拦截原地替换重启以免覆盖调试二进制；请使用 Release 构建测试热更新。"
                .to_string(),
        );
    }
    let session = {
        let slot = state
            .session
            .lock()
            .map_err(|_| "更新会话状态异常，请重新下载更新".to_string())?;
        match slot.as_ref() {
            Some(s) if s.id == session_id => s.clone(),
            _ => return Err("更新会话不存在或已失效，请重新下载更新".to_string()),
        }
    };
    let clear_session = |state: &UpdaterState| {
        if let Ok(mut slot) = state.session.lock() {
            *slot = None;
        }
    };

    if session.target_version <= current_version() {
        return Err("禁止降级或同版本替换".to_string());
    }
    let staged_path = session.staged_path.clone();
    if !staged_path.is_file() {
        clear_session(state);
        return Err("更新暂存文件不存在，请重新下载更新".to_string());
    }
    let (actual_hash, actual_size) = sha256_of_file(&staged_path)?;
    if actual_size != session.size || actual_hash != session.sha256 {
        let _ = fs::remove_file(&staged_path);
        clear_session(state);
        return Err("更新文件校验未通过（可能已被外部改动），请重新下载".to_string());
    }
    verify_pe_file_and_version(&staged_path, session.target_version)?;

    if session.asset_kind == AssetKind::Installer {
        // 安装包流程：静默安装（/S）并让安装包在成功后拉起新版（/RELAUNCH=1），
        // 当前进程立即退出释放 exe 文件占用；不做同目录热替换。
        Command::new(&staged_path)
            .args(["/S", "/RELAUNCH=1"])
            .spawn()
            .map_err(|e| format!("启动安装包失败: {e}"))?;
        clear_session(state);
        std::process::exit(0);
    }

    let current_exe = current_exe_path()?;
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| "无法定位当前程序所在目录".to_string())?;
    let staged_dir = staged_path
        .parent()
        .ok_or_else(|| "无法定位暂存文件所在目录".to_string())?;
    if exe_dir.canonicalize().ok() != staged_dir.canonicalize().ok() {
        return Err("热替换暂存文件必须与当前程序位于同一目录".to_string());
    }

    let old_exe = old_backup_path(&current_exe);
    let _ = fs::remove_file(&old_exe);

    // 1. 重命名运行中的旧 exe 为 .old（Windows 支持）
    fs::rename(&current_exe, &old_exe)
        .map_err(|e| format!("无法备份当前程序文件（可能无写入权限）: {e}"))?;

    // 2. 移入已校验的新 exe，失败立即回滚
    if let Err(e) = fs::rename(&staged_path, &current_exe) {
        let _ = fs::rename(&old_exe, &current_exe);
        return Err(format!("替换新版本程序失败，已自动回滚: {e}"));
    }

    // 3. 拉起新进程携带 --wait-pid，新进程等旧进程退出后清理 .old 并接管单实例
    let spawn_result = Command::new(&current_exe)
        .arg("--wait-pid")
        .arg(std::process::id().to_string())
        .spawn();
    if let Err(e) = spawn_result {
        let _ = fs::rename(&current_exe, &staged_path);
        let _ = fs::rename(&old_exe, &current_exe);
        return Err(format!("启动新版本程序失败，已回滚旧版本: {e}"));
    }

    clear_session(state);
    std::process::exit(0);
}

/// 从命令行参数解析 `--wait-pid <PID>`。
pub fn parse_wait_pid_from_args() -> Option<u32> {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--wait-pid" {
            return args.next().and_then(|v| v.parse::<u32>().ok());
        }
        if let Some(rest) = arg.strip_prefix("--wait-pid=") {
            return rest.parse::<u32>().ok();
        }
    }
    None
}

#[cfg(target_os = "windows")]
extern "system" {
    fn OpenProcess(dw_desired_access: u32, b_inherit_handle: i32, dw_process_id: u32) -> isize;
    fn WaitForSingleObject(h_handle: isize, dw_milliseconds: u32) -> u32;
    fn CloseHandle(h_object: isize) -> i32;
}

#[cfg(target_os = "windows")]
fn wait_for_process_exit(pid: u32, timeout_ms: u32) {
    const SYNCHRONIZE: u32 = 0x0010_0000;
    unsafe {
        let handle = OpenProcess(SYNCHRONIZE, 0, pid);
        if handle != 0 {
            let _ = WaitForSingleObject(handle, timeout_ms);
            let _ = CloseHandle(handle);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn wait_for_process_exit(_pid: u32, _timeout_ms: u32) {}

fn cleanup_update_leftovers() {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let old_exe = old_backup_path(&exe);
    if old_exe.exists() {
        let _ = fs::remove_file(&old_exe);
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(dir) = exe.parent() {
        dirs.push(dir.to_path_buf());
    }
    dirs.push(std::env::temp_dir());
    for dir in dirs {
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name_str = name.to_string_lossy();
                if name_str.starts_with(UPDATE_TMP_PREFIX)
                    && (name_str.ends_with(".tmp") || name_str.ends_with(".exe"))
                {
                    let _ = fs::remove_file(entry.path());
                }
            }
        }
    }
}

/// 更新重启后的新进程：先等旧进程退出（最多 10 秒，阻塞调用方，
/// 须在单实例互斥量获取之前调用），再清理 `.old` 与临时残留。
pub fn wait_old_process_and_cleanup(wait_pid: Option<u32>) {
    if let Some(pid) = wait_pid {
        if pid != std::process::id() {
            wait_for_process_exit(pid, 10_000);
        }
    }
    cleanup_update_leftovers();
    if wait_pid.is_some() {
        std::thread::sleep(Duration::from_millis(400));
        cleanup_update_leftovers();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_parse_and_order() {
        assert!(
            ParsedVersion::parse_tag("v0.2.0").unwrap()
                > ParsedVersion::parse_plain("0.1.0").unwrap()
        );
        assert_eq!(
            ParsedVersion::parse_tag("v1.2.3")
                .unwrap()
                .canonical_string(),
            "1.2.3"
        );
        assert!(ParsedVersion::parse_plain("1.2").is_err());
        assert!(ParsedVersion::parse_plain("1.2.x").is_err());
        assert!(ParsedVersion::parse_tag("v0.2.0-beta").is_err());
    }

    #[test]
    fn url_whitelist_allows_valid_urls() {
        assert!(validate_update_url(UPDATE_LATEST_URL, GITHUB_LATEST_PREFIX).is_ok());
        assert!(validate_asset_url(
            "https://github.com/qianxiaer/desktop-hub/releases/download/v0.2.0/desktop-hub.exe",
            "v0.2.0",
            "desktop-hub.exe"
        )
        .is_ok());
        assert!(validate_redirect_url(
            "https://release-assets.githubusercontent.com/github-production-release-asset/1/abc?sig=xyz"
        )
        .is_ok());
        assert!(validate_redirect_url(
            "https://github.com/qianxiaer/desktop-hub/releases/download/v0.2.0/latest.json"
        )
        .is_ok());
    }

    #[test]
    fn url_whitelist_rejects_bad_urls() {
        // 旧 Tag 资产拼新版清单（降级拼接）
        assert!(validate_asset_url(
            "https://github.com/qianxiaer/desktop-hub/releases/download/v0.1.0/desktop-hub.exe",
            "v0.2.0",
            "desktop-hub.exe"
        )
        .is_err());
        // 别的仓库 / 主机 / 协议
        assert!(validate_update_url(
            "https://github.com/qianxiaer/lite-office/releases/latest/download/latest.json",
            GITHUB_LATEST_PREFIX
        )
        .is_err());
        assert!(validate_update_url(
            "http://github.com/qianxiaer/desktop-hub/releases/latest/download/latest.json",
            GITHUB_LATEST_PREFIX
        )
        .is_err());
        assert!(validate_redirect_url("https://evil.example.com/desktop-hub.exe").is_err());
        assert!(
            validate_redirect_url("https://objects.githubusercontent.com/../etc/passwd").is_err()
        );
        // 编码穿越与查询参数
        assert!(validate_update_url(
            "https://github.com/qianxiaer/desktop-hub/releases/latest/download/%2e%2e/latest.json",
            GITHUB_LATEST_PREFIX
        )
        .is_err());
        assert!(validate_update_url(
            "https://github.com/qianxiaer/desktop-hub/releases/latest/download/latest.json?x=1",
            GITHUB_LATEST_PREFIX
        )
        .is_err());
    }

    #[test]
    fn sha256sums_parse() {
        let hash = "a".repeat(64);
        let content = format!("{hash}  desktop-hub.exe\n{hash} *SHA256SUMS.txt\nbad line\n");
        let map = parse_sha256sums(&content);
        assert_eq!(map.get("desktop-hub.exe"), Some(&hash));
        assert_eq!(map.len(), 2);
    }

    #[test]
    fn asset_kind_classification() {
        assert_eq!(
            classify_asset_name("desktop-hub.exe", "0.2.1"),
            Some(AssetKind::Portable)
        );
        assert_eq!(
            classify_asset_name("DesktopHub_0.2.1_x64-setup.exe", "0.2.1"),
            Some(AssetKind::Installer)
        );
        // 旧版安装包 / 仿冒名 / 其它资产不分类，绝不走安装流程
        assert_eq!(classify_asset_name("DesktopHub_0.2.0_x64-setup.exe", "0.2.1"), None);
        assert_eq!(classify_asset_name("setup.exe", "0.2.1"), None);
        assert_eq!(classify_asset_name("SHA256SUMS.txt", "0.2.1"), None);
        assert_eq!(classify_asset_name("latest.json", "0.2.1"), None);
    }

    #[test]
    fn installer_preference_and_installed_path() {
        assert!(prefer_installer(true, true));
        assert!(prefer_installer(false, false));
        assert!(!prefer_installer(false, true));
        let pf = vec![PathBuf::from(r"C:\Program Files")];
        assert!(is_installed_path(
            Path::new(r"C:\Program Files\DesktopHub\desktop-hub.exe"),
            &pf
        ));
        assert!(!is_installed_path(
            Path::new(r"D:\Tools\desktop-hub.exe"),
            &pf
        ));
        // 前缀相似但不是子目录不算已安装
        assert!(!is_installed_path(
            Path::new(r"C:\Program Files2\desktop-hub.exe"),
            &pf
        ));
    }

    #[test]
    fn pe_version_rejects_non_pe() {
        assert!(verify_pe_bytes_version(
            b"not a pe file at all........",
            ParsedVersion(0, 2, 0, 0)
        )
        .is_err());
        assert!(verify_pe_bytes_version(&[], ParsedVersion(0, 2, 0, 0)).is_err());
    }

    #[test]
    fn parse_windows_proxy_server_variants() {
        assert_eq!(parse_windows_proxy_server(""), None);
        assert_eq!(parse_windows_proxy_server("   "), None);

        let single = parse_windows_proxy_server("127.0.0.1:7897").unwrap();
        assert_eq!(single, "http://127.0.0.1:7897");
        assert!(ureq::Proxy::new(&single).is_ok());

        let with_http = parse_windows_proxy_server("http://127.0.0.1:7897").unwrap();
        assert_eq!(with_http, "http://127.0.0.1:7897");
        assert!(ureq::Proxy::new(&with_http).is_ok());

        let with_socks = parse_windows_proxy_server("socks5://127.0.0.1:7898").unwrap();
        assert_eq!(with_socks, "socks5://127.0.0.1:7898");
        assert!(ureq::Proxy::new(&with_socks).is_ok());

        let per_proto_https =
            parse_windows_proxy_server("http=127.0.0.1:7890;https=127.0.0.1:7891;socks=127.0.0.1:7892")
                .unwrap();
        assert_eq!(per_proto_https, "http://127.0.0.1:7891");
        assert!(ureq::Proxy::new(&per_proto_https).is_ok());

        let per_proto_http =
            parse_windows_proxy_server("http=127.0.0.1:7890;socks=127.0.0.1:7892").unwrap();
        assert_eq!(per_proto_http, "http://127.0.0.1:7890");
        assert!(ureq::Proxy::new(&per_proto_http).is_ok());

        let per_proto_socks = parse_windows_proxy_server("ftp=127.0.0.1:21;socks=127.0.0.1:7892").unwrap();
        assert_eq!(per_proto_socks, "socks5://127.0.0.1:7892");
        assert!(ureq::Proxy::new(&per_proto_socks).is_ok());
    }

    #[test]
    fn proxy_override_matching() {
        let local_list = "localhost;127.*;192.168.*;10.*;<local>";
        assert!(!proxy_override_bypasses_host(local_list, "github.com"));
        assert!(proxy_override_bypasses_host(local_list, "localhost"));
        assert!(proxy_override_bypasses_host(local_list, "127.0.0.1"));
        assert!(proxy_override_bypasses_host("*.github.com", "api.github.com"));
        assert!(!proxy_override_bypasses_host("*.github.com", "github.com"));
        assert!(proxy_override_bypasses_host("github.com:443", "github.com"));
        assert!(proxy_override_bypasses_host("*", "github.com"));
    }

    #[test]
    fn format_error_chain_expands_nested_sources() {
        #[derive(Debug)]
        struct InnerErr;
        impl std::fmt::Display for InnerErr {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "底层连接超时")
            }
        }
        impl std::error::Error for InnerErr {}

        #[derive(Debug)]
        struct OuterErr(InnerErr);
        impl std::fmt::Display for OuterErr {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "请求失败")
            }
        }
        impl std::error::Error for OuterErr {
            fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
                Some(&self.0)
            }
        }

        let err = OuterErr(InnerErr);
        assert_eq!(format_error_chain(&err), "请求失败 -> 底层连接超时");
    }

    #[test]
    #[ignore = "需要连接 GitHub Releases 实网验证系统代理"]
    fn live_check_for_updates_via_system_proxy() {
        let info = check_for_updates().expect("应通过系统代理成功检查更新");
        assert!(!info.latest_version.is_empty());
        println!(
            "live check ok: current={}, latest={}, has_update={}",
            info.current_version, info.latest_version, info.has_update
        );
    }
}

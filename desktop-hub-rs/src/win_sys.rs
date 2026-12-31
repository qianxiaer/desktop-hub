use crate::db::{Category, Database, ItemRecord};
use slint::{Image, Rgba8Pixel, SharedPixelBuffer};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use windows::core::{Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::{BOOL, HINSTANCE, HWND, LPARAM, MAX_PATH, POINT, RECT, S_OK, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, GetDeviceCaps, GetMonitorInfoW,
    GetObjectW, MonitorFromWindow, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER, BI_RGB,
    DIB_RGB_COLORS, HBITMAP, LOGPIXELSX, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ,
};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Controls::Dialogs::{
    GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST, OPENFILENAMEW,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_PublicDesktop, ILCreateFromPathW, ILFree,
    IShellLinkW, SHDefExtractIconW, SHFileOperationW, SHGetFileInfoW, SHGetImageList,
    SHGetKnownFolderPath, SHOpenFolderAndSelectItems, ShellExecuteW, ShellLink, FOF_ALLOWUNDO,
    FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, FO_DELETE, FO_MOVE, SHFILEINFOW,
    SHFILEOPSTRUCTW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES,
    SHIL_EXTRALARGE, SHIL_JUMBO, SLGP_RAWPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, GetCursorPos, GetIconInfo, GetSystemMetrics, GetWindowLongW, GetWindowRect,
    IsIconic, LoadImageW, SendMessageW, SetForegroundWindow, SetWindowLongW, SetWindowPos,
    ShowWindow, GWL_EXSTYLE, HICON, HWND_NOTOPMOST, HWND_TOPMOST, ICONINFO, ICON_BIG, ICON_SMALL,
    IMAGE_ICON, LR_DEFAULTCOLOR, LR_SHARED, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SW_RESTORE, SW_SHOW, SW_SHOWNORMAL, WM_SETICON,
    WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
};

const AUTOSTART_REG_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const AUTOSTART_APP_NAME: &str = "DesktopHub";

#[derive(Debug, Clone)]
pub struct DesktopItemInfo {
    pub name: String,
    pub original_name: String,
    pub path: String,
    pub item_type: String, // "shortcut" | "folder" | "file"
    pub target_exec: String,
    pub size_str: String,
    pub suffix: String,
}

#[derive(Debug, Default)]
pub struct CleanReport {
    pub cleaned: Vec<(String, String)>, // (name, category_name)
    pub failed: Vec<String>,
}

pub fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
}

pub fn to_double_null_wide(s: &str) -> Vec<u16> {
    OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .chain(std::iter::once(0))
        .collect()
}

fn from_wide_buf(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    unsafe {
        let Ok(pwstr) = SHGetKnownFolderPath(id, windows::Win32::UI::Shell::KNOWN_FOLDER_FLAG(0), None) else {
            return None;
        };
        let mut len = 0usize;
        while *pwstr.0.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(pwstr.0, len);
        let os = std::ffi::OsString::from_wide(slice);
        CoTaskMemFree(Some(pwstr.0 as *const _));
        Some(PathBuf::from(os))
    }
}

pub fn get_app_data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("DESKTOPHUB_DATA_DIR") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    let docs = known_folder(&FOLDERID_Documents).unwrap_or_else(|| {
        let home = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(home).join("Documents")
    });
    docs.join("DesktopHub")
}

pub fn get_storage_base_dir() -> PathBuf {
    let base = get_app_data_dir().join("Storage");
    let _ = std::fs::create_dir_all(&base);
    base
}

pub fn get_desktop_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let user_desktop = known_folder(&FOLDERID_Desktop).unwrap_or_else(|| {
        let home = std::env::var("USERPROFILE").unwrap_or_else(|_| ".".to_string());
        PathBuf::from(home).join("Desktop")
    });
    dirs.push(user_desktop);

    let pub_desktop = known_folder(&FOLDERID_PublicDesktop).unwrap_or_else(|| {
        let pub_dir = std::env::var("PUBLIC").unwrap_or_else(|_| r"C:\Users\Public".to_string());
        PathBuf::from(pub_dir).join("Desktop")
    });
    if pub_desktop.exists() && !dirs.iter().any(|d| d == &pub_desktop) {
        dirs.push(pub_desktop);
    }
    dirs
}

/// 获取桌面根目录修改时间戳签名，用于在唤醒时零遍历判断桌面内容是否发生变化
pub fn get_desktop_dirs_signature() -> Vec<(PathBuf, u128)> {
    get_desktop_dirs()
        .into_iter()
        .map(|d| {
            let ns = std::fs::metadata(&d)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|dur| dur.as_nanos())
                .unwrap_or(0);
            (d, ns)
        })
        .collect()
}

pub fn send_to_trash(path: &Path) -> bool {
    let abs = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    // 去掉 Windows \\?\ 长路径前缀，SHFileOperationW 不支持 \\?\
    let clean_str = abs.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let wide = to_double_null_wide(&clean_str);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: HWND(std::ptr::null_mut()),
        wFunc: FO_DELETE,
        pFrom: PCWSTR(wide.as_ptr()),
        pTo: PCWSTR::null(),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        fAnyOperationsAborted: BOOL(0),
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: PCWSTR::null(),
    };
    unsafe { SHFileOperationW(&mut op) == 0 }
}

fn move_path_shell_or_fs(src: &Path, dst: &Path) -> Result<(), String> {
    if std::fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    let src_clean = src.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let dst_clean = dst.to_string_lossy().trim_start_matches(r"\\?\").to_string();
    let w_src = to_double_null_wide(&src_clean);
    let w_dst = to_double_null_wide(&dst_clean);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: HWND(std::ptr::null_mut()),
        wFunc: FO_MOVE,
        pFrom: PCWSTR(w_src.as_ptr()),
        pTo: PCWSTR(w_dst.as_ptr()),
        fFlags: (FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        fAnyOperationsAborted: BOOL(0),
        hNameMappings: std::ptr::null_mut(),
        lpszProgressTitle: PCWSTR::null(),
    };
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc == 0 && dst.exists() {
        Ok(())
    } else {
        Err(format!("移动文件失败 (Win32 code={rc})"))
    }
}

struct ComGuard(bool);
impl ComGuard {
    fn new() -> Self {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        Self(hr.is_ok())
    }
}
impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

fn expand_env_vars(input: &str) -> String {
    let w = to_wide(input);
    let mut buf = vec![0u16; 1024];
    let n = unsafe { ExpandEnvironmentStringsW(PCWSTR(w.as_ptr()), Some(&mut buf)) };
    if n > 0 && (n as usize) <= buf.len() {
        from_wide_buf(&buf)
    } else {
        input.to_string()
    }
}

fn normalize_target_path(path_str: &str) -> String {
    let cleaned = path_str.trim().trim_matches('"').trim();
    if cleaned.is_empty() {
        return String::new();
    }
    let expanded = expand_env_vars(cleaned);
    let mut norm = expanded.replace('/', "\\").to_lowercase();
    while norm.ends_with('\\') && norm.len() > 3 {
        norm.pop();
    }
    norm
}

fn normalize_arguments(args: &str) -> String {
    args.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

fn normalize_url(url_str: &str) -> String {
    let cleaned = url_str.trim().trim_matches('"').trim();
    if cleaned.is_empty() {
        return String::new();
    }
    if let Some(pos) = cleaned.find("://") {
        let scheme = cleaned[..pos].to_lowercase();
        let rest = &cleaned[pos + 3..];
        let (auth_and_path, tail) = match rest.find(['?', '#']) {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, ""),
        };
        let (host, path) = match auth_and_path.find('/') {
            Some(idx) => (&auth_and_path[..idx], &auth_and_path[idx..]),
            None => (auth_and_path, ""),
        };
        let norm_path = if path == "/" { "" } else { path };
        return format!("{scheme}://{}{norm_path}{tail}", host.to_lowercase());
    }
    cleaned.to_lowercase()
}

pub fn resolve_lnk_details(lnk_path: &Path) -> (String, String) {
    let _com = ComGuard::new();
    unsafe {
        let Ok(link): Result<IShellLinkW, _> =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
        else {
            return (String::new(), String::new());
        };
        let Ok(pf): Result<IPersistFile, _> = link.cast() else {
            return (String::new(), String::new());
        };
        let w_path = to_wide(&lnk_path.to_string_lossy());
        if pf.Load(PCWSTR(w_path.as_ptr()), STGM_READ).is_err() {
            return (String::new(), String::new());
        }
        let mut target_buf = vec![0u16; MAX_PATH as usize * 2];
        let mut args_buf = vec![0u16; 2048];
        let _ = link.GetPath(&mut target_buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32);
        let _ = link.GetArguments(&mut args_buf);
        let mut target = from_wide_buf(&target_buf);
        if target.is_empty() {
            let _ = link.GetPath(&mut target_buf, std::ptr::null_mut(), 0);
            target = from_wide_buf(&target_buf);
        } else {
            target = expand_env_vars(&target);
        }
        let args = from_wide_buf(&args_buf);
        (target, args)
    }
}

pub fn resolve_url_shortcut(url_path: &Path) -> String {
    let Ok(bytes) = std::fs::read(url_path) else {
        return String::new();
    };
    let text = if bytes.starts_with(&[0xff, 0xfe]) {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };

    let mut in_internet_section = false;
    let mut fallback = String::new();
    for line in text.lines() {
        let s = line.trim();
        if s.is_empty() || s.starts_with(';') || s.starts_with('#') {
            continue;
        }
        if s.starts_with('[') && s.ends_with(']') {
            in_internet_section = s.eq_ignore_ascii_case("[internetshortcut]");
            continue;
        }
        if let Some((k, v)) = s.split_once('=') {
            if k.trim().eq_ignore_ascii_case("url") {
                let val = v.trim().to_string();
                if in_internet_section {
                    return val;
                }
                if fallback.is_empty() {
                    fallback = val;
                }
            }
        }
    }
    fallback
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ShortcutSig {
    Lnk(String, String),
    Url(String),
}

fn get_shortcut_signature(path: &Path) -> Option<ShortcutSig> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase();
    if ext == "lnk" {
        let (target, args) = resolve_lnk_details(path);
        let norm_t = normalize_target_path(&target);
        if norm_t.is_empty() {
            return None;
        }
        Some(ShortcutSig::Lnk(norm_t, normalize_arguments(&args)))
    } else if ext == "url" {
        let url = resolve_url_shortcut(path);
        let norm_u = normalize_url(&url);
        if norm_u.is_empty() {
            return None;
        }
        Some(ShortcutSig::Url(norm_u))
    } else {
        None
    }
}

fn inspect_path_entry(path: &Path) -> Option<(DesktopItemInfo, Option<ShortcutSig>)> {
    if !path.exists() {
        return None;
    }
    let file_name = path.file_name()?.to_string_lossy().into_owned();
    let is_dir = path.is_dir();
    let suffix = if is_dir {
        String::new()
    } else {
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| format!(".{}", e.to_lowercase()))
            .unwrap_or_default()
    };

    let mut item_type = if is_dir { "folder" } else { "file" }.to_string();
    let mut target_exec = String::new();
    let display_name = if is_dir {
        file_name.clone()
    } else {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&file_name)
            .to_string()
    };
    let mut entry_sig: Option<ShortcutSig> = None;

    if !is_dir && suffix == ".lnk" {
        item_type = "shortcut".to_string();
        let (t, a) = resolve_lnk_details(path);
        target_exec = t;
        let nt = normalize_target_path(&target_exec);
        if !nt.is_empty() {
            entry_sig = Some(ShortcutSig::Lnk(nt, normalize_arguments(&a)));
        }
    } else if !is_dir && suffix == ".url" {
        item_type = "shortcut".to_string();
        target_exec = resolve_url_shortcut(path);
        let nu = normalize_url(&target_exec);
        if !nu.is_empty() {
            entry_sig = Some(ShortcutSig::Url(nu));
        }
    }

    let size_str = if !is_dir {
        std::fs::metadata(path)
            .map(|m| format_size(m.len()))
            .unwrap_or_default()
    } else {
        String::new()
    };

    let abs_path = path
        .canonicalize()
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_string();

    Some((
        DesktopItemInfo {
            name: display_name,
            original_name: file_name,
            path: abs_path,
            item_type,
            target_exec,
            size_str,
            suffix,
        },
        entry_sig,
    ))
}

pub fn build_desktop_item_info(path: &Path) -> Option<DesktopItemInfo> {
    inspect_path_entry(path).map(|(info, _)| info)
}

pub fn scan_and_clean_desktop_items(
    archived_shortcuts: &[ItemRecord],
    auto_clean_duplicates: bool,
) -> (Vec<DesktopItemInfo>, CleanReport) {
    let mut results = Vec::new();
    let mut report = CleanReport::default();
    let ignored: HashSet<&'static str> = [
        "desktop.ini",
        "thumbs.db",
        "desktophub.exe",
        "desktophub.lnk",
        "desktop hub.lnk",
        "desktop hub.exe",
    ]
    .into_iter()
    .collect();

    // 建立已收纳快捷方式索引
    let mut lnk_by_target: HashMap<String, Vec<&ItemRecord>> = HashMap::new();
    let mut unknown_by_name: HashMap<String, Vec<&ItemRecord>> = HashMap::new();
    let mut url_records: Vec<&ItemRecord> = Vec::new();

    for rec in archived_shortcuts {
        if rec.status != 1 || rec.item_type != "shortcut" || rec.current_storage_path.is_empty() {
            continue;
        }
        let sp = Path::new(&rec.current_storage_path);
        if !sp.exists() {
            continue;
        }
        let ext = sp
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        if ext == "url" {
            url_records.push(rec);
        } else if ext == "lnk" {
            let nt = normalize_target_path(&rec.target_exec_path);
            if !nt.is_empty() {
                lnk_by_target.entry(nt).or_default().push(rec);
            } else if !rec.original_name.is_empty() {
                unknown_by_name
                    .entry(rec.original_name.to_lowercase())
                    .or_default()
                    .push(rec);
            }
        }
    }

    let has_archived =
        !lnk_by_target.is_empty() || !unknown_by_name.is_empty() || !url_records.is_empty();
    let mut sig_cache: HashMap<i64, Option<ShortcutSig>> = HashMap::new();
    let mut url_map: Option<HashMap<ShortcutSig, &ItemRecord>> = None;
    let mut seen_names: HashSet<String> = HashSet::new();

    for desktop in get_desktop_dirs() {
        let Ok(read_dir) = std::fs::read_dir(&desktop) else {
            continue;
        };
        for entry in read_dir.flatten() {
            let path = entry.path();
            let Some((info, entry_sig)) = inspect_path_entry(&path) else {
                continue;
            };
            let name_lower = info.original_name.to_lowercase();
            if ignored.contains(name_lower.as_str()) {
                continue;
            }
            let item_type = info.item_type.clone();
            let display_name = info.name.clone();

            if auto_clean_duplicates && has_archived && item_type == "shortcut" {
                if let Some(ref sig) = entry_sig {
                    let matched: Option<&ItemRecord> = match sig {
                        ShortcutSig::Lnk(nt, _) => {
                            let mut cands = lnk_by_target.get(nt).cloned().unwrap_or_default();
                            if let Some(extra) = unknown_by_name.get(&name_lower) {
                                for r in extra {
                                    if !cands.iter().any(|c| c.id == r.id) {
                                        cands.push(r);
                                    }
                                }
                            }
                            cands.into_iter().find(|rec| {
                                let cached = sig_cache.entry(rec.id).or_insert_with(|| {
                                    get_shortcut_signature(Path::new(&rec.current_storage_path))
                                });
                                cached.as_ref() == Some(sig)
                            })
                        }
                        ShortcutSig::Url(_) => {
                            if url_map.is_none() {
                                let mut m = HashMap::new();
                                for rec in &url_records {
                                    let cached = sig_cache.entry(rec.id).or_insert_with(|| {
                                        get_shortcut_signature(Path::new(&rec.current_storage_path))
                                    });
                                    if let Some(cs) = cached.clone() {
                                        m.entry(cs).or_insert(*rec);
                                    }
                                }
                                url_map = Some(m);
                            }
                            url_map.as_ref().and_then(|m| m.get(sig).copied())
                        }
                    };

                    if let Some(rec) = matched {
                        if send_to_trash(&path) && !path.exists() {
                            report
                                .cleaned
                                .push((display_name.clone(), rec.category_name.clone()));
                            continue;
                        } else {
                            report.failed.push(display_name.clone());
                        }
                    }
                }
            }

            if !seen_names.insert(name_lower) {
                continue;
            }
            results.push(info);
        }
    }

    results.sort_by(|a, b| {
        let prio = |t: &str| match t {
            "shortcut" => 1,
            "folder" => 2,
            _ => 3,
        };
        prio(&a.item_type)
            .cmp(&prio(&b.item_type))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });

    (results, report)
}

fn format_size(sz: u64) -> String {
    if sz < 1024 {
        format!("{sz} B")
    } else if sz < 1024 * 1024 {
        format!("{:.1} KB", sz as f64 / 1024.0)
    } else {
        format!("{:.1} MB", sz as f64 / (1024.0 * 1024.0))
    }
}

fn get_unique_destination(dest_dir: &Path, filename: &str) -> PathBuf {
    let _ = std::fs::create_dir_all(dest_dir);
    let candidate = dest_dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }
    let p = Path::new(filename);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(filename);
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))
        .unwrap_or_default();
    let mut counter = 1u32;
    loop {
        let c = dest_dir.join(format!("{stem}_{counter}{ext}"));
        if !c.exists() {
            return c;
        }
        counter += 1;
    }
}

pub fn archive_item(
    item: &DesktopItemInfo,
    category: &Category,
    db: &Database,
) -> Result<(i64, String), String> {
    let src = Path::new(&item.path);
    if !src.exists() {
        return Err(format!("桌面文件已不存在: {}", item.path));
    }
    let storage_base = get_storage_base_dir();
    let sub = match item.item_type.as_str() {
        "shortcut" => "Shortcuts",
        "folder" => "Folders",
        _ => "Files",
    };
    let target_dir = storage_base.join(sub).join(&category.name);
    let _ = std::fs::create_dir_all(&target_dir);
    let file_name = src
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&item.original_name);
    let dst = get_unique_destination(&target_dir, file_name);
    move_path_shell_or_fs(src, &dst)?;
    let dst_str = dst.to_string_lossy().into_owned();
    let id = db
        .add_item(
            category.id,
            &item.name,
            &item.original_name,
            &item.item_type,
            &item.path,
            &dst_str,
            &item.target_exec,
        )
        .map_err(|e| e.to_string())?;
    Ok((id, dst_str))
}

pub fn restore_item(rec: &ItemRecord, db: &Database) -> Result<String, String> {
    let cur = Path::new(&rec.current_storage_path);
    if !cur.exists() {
        return Err(format!("收纳库中文件不存在: {}", rec.current_storage_path));
    }
    let desktop_dir = Path::new(&rec.original_desktop_path)
        .parent()
        .filter(|p| p.exists())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| get_desktop_dirs().into_iter().next().unwrap());

    let dst = get_unique_destination(&desktop_dir, &rec.original_name);
    move_path_shell_or_fs(cur, &dst)?;
    let dst_str = dst.to_string_lossy().into_owned();
    db.update_item_status(rec.id, 0, Some(&dst_str))
        .map_err(|e| e.to_string())?;
    Ok(dst_str)
}

pub fn shell_open_with_verb(path: &str, verb: &str) -> Result<(), String> {
    let w_verb = to_wide(verb);
    let w_file = to_wide(path);
    let h = unsafe {
        ShellExecuteW(
            None,
            PCWSTR(w_verb.as_ptr()),
            PCWSTR(w_file.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    if (h.0 as isize) <= 32 {
        Err(format!("无法以 {verb} 方式打开路径: {path}"))
    } else {
        Ok(())
    }
}

pub fn shell_open_async_verb(path: String, verb: &'static str) {
    std::thread::spawn(move || {
        let _com = ComGuard::new();
        let _ = shell_open_with_verb(&path, verb);
    });
}

pub fn shell_open_async(path: String) {
    shell_open_async_verb(path, "open");
}

pub fn launch_item_with_mode(rec: &ItemRecord, db: &Database, as_admin: bool) -> Result<(), String> {
    let p1 = Path::new(&rec.current_storage_path);
    let p2 = Path::new(&rec.target_exec_path);
    let target = if !rec.current_storage_path.is_empty() && p1.exists() {
        rec.current_storage_path.clone()
    } else if !rec.target_exec_path.is_empty() && p2.exists() {
        rec.target_exec_path.clone()
    } else {
        return Err("目标路径已不存在".to_string());
    };
    let _ = db.increment_click_count(rec.id);
    shell_open_async_verb(target, if as_admin { "runas" } else { "open" });
    Ok(())
}

#[derive(Debug, Clone)]
pub struct BrokenItemInfo {
    pub id: i64,
    pub name: String,
    pub category_name: String,
    pub storage_path: String,
    pub reason: String,
}

fn is_local_filesystem_path(raw: &str) -> bool {
    let s = raw.trim();
    if s.is_empty() {
        return false;
    }
    let lower = s.to_ascii_lowercase();
    if lower.contains("://") || lower.starts_with("shell:") || lower.starts_with("ms-") {
        return false;
    }
    let bytes = s.as_bytes();
    (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/'))
        || s.starts_with(r"\\")
}

/// 保守检测已失效（死链）的已收纳卡片，避免误伤网页/UWP 等非本地文件快捷方式
pub fn detect_broken_items(items: &[ItemRecord]) -> Vec<BrokenItemInfo> {
    let mut broken = Vec::new();
    for rec in items {
        let storage_missing =
            !rec.current_storage_path.is_empty() && !Path::new(&rec.current_storage_path).exists();
        if storage_missing {
            broken.push(BrokenItemInfo {
                id: rec.id,
                name: rec.name.clone(),
                category_name: rec.category_name.clone(),
                storage_path: rec.current_storage_path.clone(),
                reason: "本地收纳文件已丢失".to_string(),
            });
            continue;
        }
        if rec.item_type == "shortcut"
            && rec.original_name.to_ascii_lowercase().ends_with(".lnk")
            && !rec.target_exec_path.is_empty()
        {
            let expanded = expand_env_vars(&rec.target_exec_path);
            if is_local_filesystem_path(&expanded) && !Path::new(&expanded).exists() {
                broken.push(BrokenItemInfo {
                    id: rec.id,
                    name: rec.name.clone(),
                    category_name: rec.category_name.clone(),
                    storage_path: rec.current_storage_path.clone(),
                    reason: format!("指向程序不存在: {expanded}"),
                });
            }
        }
    }
    broken
}

pub fn open_in_explorer(path: &str) {
    let normalized = path.replace('/', "\\");
    std::thread::spawn(move || {
        let _com = ComGuard::new();
        let w_path = to_wide(&normalized);
        let ok = unsafe {
            let pidl = ILCreateFromPathW(PCWSTR(w_path.as_ptr()));
            if !pidl.is_null() {
                let res = SHOpenFolderAndSelectItems(pidl, None, 0).is_ok();
                ILFree(Some(pidl as *const _));
                res
            } else {
                false
            }
        };
        if !ok {
            let _ = std::process::Command::new("explorer.exe")
                .raw_arg(format!("/select,\"{normalized}\""))
                .spawn();
        }
    });
}

pub fn copy_to_clipboard(text: &str) -> bool {
    let wide = to_wide(text);
    let byte_len = wide.len() * 2;
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, byte_len) else {
            let _ = CloseClipboard();
            return false;
        };
        let ptr = GlobalLock(hmem) as *mut u16;
        if !ptr.is_null() {
            std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr, wide.len());
            let _ = GlobalUnlock(hmem);
            let _ = SetClipboardData(13, windows::Win32::Foundation::HANDLE(hmem.0)); // CF_UNICODETEXT = 13
        }
        let _ = CloseClipboard();
    }
    true
}

pub fn get_autostart_state() -> bool {
    let w_key = to_wide(AUTOSTART_REG_KEY);
    let w_val = to_wide(AUTOSTART_APP_NAME);
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(w_key.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return false;
        }
        let mut buf = vec![0u16; 512];
        let mut byte_len = (buf.len() * 2) as u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(w_val.as_ptr()),
            None,
            None,
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut byte_len),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        ok && !from_wide_buf(&buf).trim().is_empty()
    }
}

pub fn set_autostart_state(enabled: bool) -> bool {
    let w_key = to_wide(AUTOSTART_REG_KEY);
    let w_val = to_wide(AUTOSTART_APP_NAME);
    unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(w_key.as_ptr()),
            0,
            KEY_SET_VALUE,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let ok = if enabled {
            let exe = std::env::current_exe().unwrap_or_default();
            let cmd = format!("\"{}\" --autostart", exe.to_string_lossy());
            let w_cmd = to_wide(&cmd);
            let bytes = std::slice::from_raw_parts(w_cmd.as_ptr() as *const u8, w_cmd.len() * 2);
            RegSetValueExW(hkey, PCWSTR(w_val.as_ptr()), 0, REG_SZ, Some(bytes)).is_ok()
        } else {
            let _ = RegDeleteValueW(hkey, PCWSTR(w_val.as_ptr()));
            true
        };
        let _ = RegCloseKey(hkey);
        ok
    }
}

/// 若已开启开机自启但注册表指向旧路径（如程序迁移或旧版路径），校准为当前可执行文件路径
pub fn sync_autostart_if_needed() {
    let w_key = to_wide(AUTOSTART_REG_KEY);
    let w_val = to_wide(AUTOSTART_APP_NAME);
    let current = unsafe {
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(w_key.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return;
        }
        let mut buf = vec![0u16; 512];
        let mut byte_len = (buf.len() * 2) as u32;
        let ok = RegQueryValueExW(
            hkey,
            PCWSTR(w_val.as_ptr()),
            None,
            None,
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut byte_len),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        if !ok {
            return;
        }
        from_wide_buf(&buf).trim().to_string()
    };
    if current.is_empty() {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        let expected = format!("\"{}\" --autostart", exe.to_string_lossy());
        if !current.eq_ignore_ascii_case(&expected) {
            let _ = set_autostart_state(true);
        }
    }
}

pub fn ensure_desktop_shortcut_on_first_launch(db: &Database) -> bool {
    if db.get_setting("desktop_shortcut_created", "0") == "1" {
        return false;
    }
    let Some(desktop) = get_desktop_dirs().into_iter().next() else {
        return false;
    };
    let lnk_path = desktop.join("DesktopHub.lnk");
    if lnk_path.exists() {
        db.set_setting("desktop_shortcut_created", "1");
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let _com = ComGuard::new();
    unsafe {
        let Ok(link): Result<IShellLinkW, _> =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
        else {
            return false;
        };
        let Ok(pf): Result<IPersistFile, _> = link.cast() else {
            return false;
        };
        let w_exe = to_wide(&exe.to_string_lossy());
        let w_dir = to_wide(
            &exe.parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
        );
        let w_desc = to_wide("DesktopHub - 桌面极简收纳盒");
        let w_lnk = to_wide(&lnk_path.to_string_lossy());
        let _ = link.SetPath(PCWSTR(w_exe.as_ptr()));
        let _ = link.SetWorkingDirectory(PCWSTR(w_dir.as_ptr()));
        let _ = link.SetDescription(PCWSTR(w_desc.as_ptr()));
        let _ = link.SetIconLocation(PCWSTR(w_exe.as_ptr()), 0);
        if pf.Save(PCWSTR(w_lnk.as_ptr()), true).is_ok() {
            db.set_setting("desktop_shortcut_created", "1");
            return true;
        }
    }
    false
}

pub fn pick_image_file(owner: Option<HWND>) -> Option<String> {
    let filter: Vec<u16> = "图片文件 (*.png;*.jpg;*.jpeg;*.webp;*.bmp)\0*.png;*.jpg;*.jpeg;*.webp;*.bmp\0所有文件 (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let mut file_buf = vec![0u16; 1024];
    let title = to_wide("选择壁纸背景图片");
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: owner.unwrap_or(HWND(std::ptr::null_mut())),
        lpstrFilter: PCWSTR(filter.as_ptr()),
        lpstrFile: PWSTR(file_buf.as_mut_ptr()),
        nMaxFile: file_buf.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    let ok = unsafe { GetOpenFileNameW(&mut ofn).as_bool() };
    if ok {
        Some(from_wide_buf(&file_buf))
    } else {
        None
    }
}

#[derive(Clone)]
pub struct RawRgba {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl RawRgba {
    pub fn into_slint_image(self) -> Image {
        let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
            &self.pixels,
            self.width,
            self.height,
        );
        Image::from_rgba8(buf)
    }
}

fn get_icon_cache_dir() -> PathBuf {
    let dir = get_app_data_dir().join("IconCache");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn fnv1a_64(s: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in s.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn file_mtime_secs(path: &str) -> u64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

struct Fnv64(u64);

impl Fnv64 {
    fn new() -> Self {
        Self(0xcbf29ce484222325)
    }

    fn write_bytes(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= b as u64;
            self.0 = self.0.wrapping_mul(0x100000001b3);
        }
    }

    fn write_u64(&mut self, v: u64) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_u32(&mut self, v: u32) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_i32(&mut self, v: i32) {
        self.write_bytes(&v.to_le_bytes());
    }

    fn write_str_lower(&mut self, s: &str) {
        for b in s.as_bytes() {
            self.write_bytes(&[b.to_ascii_lowercase()]);
        }
        self.write_bytes(&[0xff]);
    }

    fn finish(self) -> u64 {
        self.0
    }
}

fn file_stamp(path: &str) -> (u64, u32, u64) {
    let Ok(meta) = std::fs::metadata(path) else {
        return (0, 0, 0);
    };
    let (secs, nanos) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| (d.as_secs(), d.subsec_nanos()))
        .unwrap_or((0, 0));
    (secs, nanos, meta.len())
}

fn hash_file_stamp(h: &mut Fnv64, path: &str) {
    h.write_str_lower(path);
    let (secs, nanos, len) = file_stamp(path);
    h.write_u64(secs);
    h.write_u32(nanos);
    h.write_u64(len);
}

fn is_direct_icon_container(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            e.eq_ignore_ascii_case("exe")
                || e.eq_ignore_ascii_case("ico")
                || e.eq_ignore_ascii_case("dll")
                || e.eq_ignore_ascii_case("scr")
        })
}

fn resolve_desktop_ini_icon_file(dir_path: &Path) -> Option<String> {
    let ini_path = dir_path.join("desktop.ini");
    let meta = std::fs::metadata(&ini_path).ok()?;
    if meta.len() > 65_536 {
        return None;
    }
    let bytes = std::fs::read(&ini_path).ok()?;
    let text = if bytes.starts_with(&[0xff, 0xfe]) {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };

    let mut icon_resource = None;
    let mut icon_file = None;
    for line in text.lines() {
        let s = line.trim();
        if s.is_empty() || s.starts_with(';') || s.starts_with('#') || s.starts_with('[') {
            continue;
        }
        let Some((k, v)) = s.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let val = v.trim();
        if key.eq_ignore_ascii_case("IconResource") && !val.is_empty() {
            let path_part = match val.rsplit_once(',') {
                Some((p, idx)) if idx.trim().parse::<i32>().is_ok() => p,
                _ => val,
            };
            let cleaned = path_part.trim().trim_matches('"').trim();
            if !cleaned.is_empty() {
                icon_resource = Some(expand_env_vars(cleaned));
            }
        } else if key.eq_ignore_ascii_case("IconFile") && !val.is_empty() {
            let cleaned = val.trim_matches('"').trim();
            if !cleaned.is_empty() {
                icon_file = Some(expand_env_vars(cleaned));
            }
        }
    }

    let raw = icon_resource.or(icon_file)?;
    let p = Path::new(&raw);
    if p.is_absolute() {
        Some(raw)
    } else {
        Some(dir_path.join(p).to_string_lossy().into_owned())
    }
}

enum ResolvedIconTarget {
    Lnk {
        icon_loc: Option<(String, i32)>,
        target_path: String,
    },
    Url {
        icon_loc: Option<(String, i32)>,
    },
    Other,
}

fn compute_icon_fingerprint_and_meta(
    key: &str,
    target: &str,
    use_attrs: bool,
    is_dir: bool,
) -> (u64, ResolvedIconTarget) {
    let is_shared = key == "__std_folder__" || key == "__std_file__" || key.starts_with("ext:");
    if is_shared || use_attrs {
        return (0, ResolvedIconTarget::Other);
    }

    let mut h = Fnv64::new();
    hash_file_stamp(&mut h, target);

    if !is_dir {
        if let Some(ext) = Path::new(target).extension().and_then(|e| e.to_str()) {
            if ext.eq_ignore_ascii_case("lnk") {
                let (icon_loc, target_path) = resolve_lnk_icon_and_target(Path::new(target));
                if let Some((ref ip, idx)) = icon_loc {
                    h.write_bytes(b"loc");
                    h.write_str_lower(ip);
                    h.write_i32(idx);
                    hash_file_stamp(&mut h, ip);
                }
                if !target_path.is_empty() {
                    h.write_bytes(b"tgt");
                    hash_file_stamp(&mut h, &target_path);
                    let tp = Path::new(&target_path);
                    if tp.is_dir() {
                        let ini_str = tp.join("desktop.ini").to_string_lossy().into_owned();
                        h.write_bytes(b"tini");
                        hash_file_stamp(&mut h, &ini_str);
                        if let Some(icon_f) = resolve_desktop_ini_icon_file(tp) {
                            h.write_bytes(b"ticon");
                            hash_file_stamp(&mut h, &icon_f);
                        }
                    }
                }
                return (
                    h.finish(),
                    ResolvedIconTarget::Lnk {
                        icon_loc,
                        target_path,
                    },
                );
            }
            if ext.eq_ignore_ascii_case("url") {
                let icon_loc = resolve_url_icon_location(Path::new(target));
                if let Some((ref ip, idx)) = icon_loc {
                    h.write_bytes(b"url");
                    h.write_str_lower(ip);
                    h.write_i32(idx);
                    hash_file_stamp(&mut h, ip);
                }
                return (h.finish(), ResolvedIconTarget::Url { icon_loc });
            }
        }
    } else {
        let dir_p = Path::new(target);
        let ini_str = dir_p.join("desktop.ini").to_string_lossy().into_owned();
        h.write_bytes(b"ini");
        hash_file_stamp(&mut h, &ini_str);
        if let Some(icon_f) = resolve_desktop_ini_icon_file(dir_p) {
            h.write_bytes(b"icon");
            hash_file_stamp(&mut h, &icon_f);
        }
    }

    (h.finish(), ResolvedIconTarget::Other)
}

#[cfg(test)]
pub fn compute_icon_fingerprint(
    key: &str,
    target: &str,
    use_attrs: bool,
    is_dir: bool,
) -> u64 {
    compute_icon_fingerprint_and_meta(key, target, use_attrs, is_dir).0
}

pub fn load_scaled_wallpaper_raw(path: &str, max_w: u32, max_h: u32) -> Option<RawRgba> {
    let cache_file = get_icon_cache_dir().join("wallpaper_v1.rgba");
    let path_hash = fnv1a_64(&path.to_lowercase());
    let mtime = file_mtime_secs(path);

    if mtime > 0 {
        if let Ok(bytes) = std::fs::read(&cache_file) {
            if bytes.len() >= 28 && &bytes[0..4] == b"DHW1" {
                let c_hash = u64::from_le_bytes(bytes[4..12].try_into().ok()?);
                let c_mtime = u64::from_le_bytes(bytes[12..20].try_into().ok()?);
                let cw = u32::from_le_bytes(bytes[20..24].try_into().ok()?);
                let ch = u32::from_le_bytes(bytes[24..28].try_into().ok()?);
                let expected = 28usize.saturating_add((cw as usize).saturating_mul(ch as usize).saturating_mul(4));
                if c_hash == path_hash
                    && c_mtime == mtime
                    && (1..=4096).contains(&cw)
                    && (1..=4096).contains(&ch)
                    && cw <= max_w
                    && ch <= max_h
                    && bytes.len() == expected
                {
                    return Some(RawRgba {
                        width: cw,
                        height: ch,
                        pixels: bytes[28..].to_vec(),
                    });
                }
            }
        }
    }

    let img = image::open(path).ok()?;
    let resized = if img.width() > max_w || img.height() > max_h {
        img.resize_to_fill(max_w, max_h, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let rgba = resized.to_rgba8();
    let w = rgba.width();
    let h = rgba.height();
    let pixels = rgba.into_raw();

    if mtime > 0 && pixels.len() == (w as usize) * (h as usize) * 4 {
        let mut buf = Vec::with_capacity(28 + pixels.len());
        buf.extend_from_slice(b"DHW1");
        buf.extend_from_slice(&path_hash.to_le_bytes());
        buf.extend_from_slice(&mtime.to_le_bytes());
        buf.extend_from_slice(&w.to_le_bytes());
        buf.extend_from_slice(&h.to_le_bytes());
        buf.extend_from_slice(&pixels);
        let _ = std::fs::write(&cache_file, &buf);
    }

    Some(RawRgba {
        width: w,
        height: h,
        pixels,
    })
}

pub fn load_scaled_wallpaper(path: &str, max_w: u32, max_h: u32) -> Option<Image> {
    load_scaled_wallpaper_raw(path, max_w, max_h).map(RawRgba::into_slint_image)
}

pub fn resolve_icon_key_and_target(
    primary_path: &str,
    fallback_path: &str,
    is_dir: bool,
) -> (String, String, bool) {
    if !is_dir
        && !fallback_path.is_empty()
        && Path::new(fallback_path)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
        && Path::new(fallback_path).exists()
    {
        return (
            format!("lnk:{}", fallback_path.to_lowercase()),
            fallback_path.to_string(),
            false,
        );
    }

    let real_path = if !primary_path.is_empty() && Path::new(primary_path).exists() {
        primary_path
    } else if !fallback_path.is_empty() && Path::new(fallback_path).exists() {
        fallback_path
    } else {
        ""
    };

    if is_dir {
        if !real_path.is_empty() && Path::new(real_path).join("desktop.ini").exists() {
            return (
                format!("dir:{}", real_path.to_lowercase()),
                real_path.to_string(),
                false,
            );
        }
        return (
            "__std_folder__".to_string(),
            if !real_path.is_empty() {
                real_path.to_string()
            } else {
                "folder".to_string()
            },
            real_path.is_empty(),
        );
    }

    let ext_source = if !real_path.is_empty() {
        real_path
    } else {
        fallback_path
    };
    let ext = Path::new(ext_source)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{}", e.to_lowercase()))
        .unwrap_or_default();

    const UNIQUE_EXTS: &[&str] = &[
        ".exe", ".lnk", ".url", ".ico", ".msi", ".scr", ".cpl", ".msc", ".appref-ms",
    ];

    if !real_path.is_empty() {
        if UNIQUE_EXTS.contains(&ext.as_str()) {
            (real_path.to_lowercase(), real_path.to_string(), false)
        } else {
            let key = if !ext.is_empty() {
                format!("ext:{ext}")
            } else {
                "__std_file__".to_string()
            };
            (key, real_path.to_string(), false)
        }
    } else {
        let key = if !ext.is_empty() {
            format!("ext:{ext}")
        } else {
            "__std_file__".to_string()
        };
        let target = if !ext.is_empty() {
            format!("dummy{ext}")
        } else {
            "file.dat".to_string()
        };
        (key, target, true)
    }
}

pub fn load_or_extract_icon_raw_if_changed(
    key: &str,
    target: &str,
    use_attrs: bool,
    is_dir: bool,
    known_fp: Option<u64>,
) -> Option<(u64, RawRgba)> {
    let (expected_fp, meta) = compute_icon_fingerprint_and_meta(key, target, use_attrs, is_dir);
    if known_fp == Some(expected_fp) {
        return None;
    }

    let cache_file = get_icon_cache_dir().join(format!("v1_{:016x}.rgba", fnv1a_64(key)));

    if let Ok(bytes) = std::fs::read(&cache_file) {
        if bytes.len() >= 20 && &bytes[0..4] == b"DHI2" {
            let cw = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
            let ch = u32::from_le_bytes(bytes[8..12].try_into().ok()?);
            let c_fp = u64::from_le_bytes(bytes[12..20].try_into().ok()?);
            let expected =
                20usize.saturating_add((cw as usize).saturating_mul(ch as usize).saturating_mul(4));
            if c_fp == expected_fp
                && (1..=256).contains(&cw)
                && (1..=256).contains(&ch)
                && bytes.len() == expected
            {
                return Some((
                    expected_fp,
                    RawRgba {
                        width: cw,
                        height: ch,
                        pixels: bytes[20..].to_vec(),
                    },
                ));
            }
        }
    }

    let raw = extract_icon_raw_with_meta(target, use_attrs, is_dir, meta)?;
    if raw.pixels.len() == (raw.width as usize) * (raw.height as usize) * 4 {
        let mut buf = Vec::with_capacity(20 + raw.pixels.len());
        buf.extend_from_slice(b"DHI2");
        buf.extend_from_slice(&raw.width.to_le_bytes());
        buf.extend_from_slice(&raw.height.to_le_bytes());
        buf.extend_from_slice(&expected_fp.to_le_bytes());
        buf.extend_from_slice(&raw.pixels);
        let _ = std::fs::write(&cache_file, &buf);
    }
    Some((expected_fp, raw))
}

pub fn load_or_extract_icon_raw_with_fp(
    key: &str,
    target: &str,
    use_attrs: bool,
    is_dir: bool,
) -> Option<(u64, RawRgba)> {
    load_or_extract_icon_raw_if_changed(key, target, use_attrs, is_dir, None)
}

/// 清理 IconCache 目录中已失效或超出数量上限的过期孤儿 `.rgba` 缓存
pub fn prune_icon_cache(active_keys: &HashSet<String>, keep_wallpaper: bool) -> usize {
    let dir = get_icon_cache_dir();
    let Ok(rd) = std::fs::read_dir(&dir) else {
        return 0;
    };

    let mut keep_names: HashSet<String> = active_keys
        .iter()
        .map(|k| format!("v1_{:016x}.rgba", fnv1a_64(k)))
        .collect();
    if keep_wallpaper {
        keep_names.insert("wallpaper_v1.rgba".to_string());
    }

    let max_age = std::time::Duration::from_secs(14 * 24 * 3600);
    let mut kept_total = 0usize;
    let mut removed = 0usize;
    let mut unused_recent: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();

    for entry in rd.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !fname.ends_with(".rgba") {
            continue;
        }
        if keep_names.contains(fname) {
            kept_total += 1;
            continue;
        }
        let modified = entry
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
        let expired = modified
            .elapsed()
            .map(|e| e > max_age)
            .unwrap_or(false);
        if expired {
            if std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        } else {
            unused_recent.push((modified, path));
        }
    }

    const MAX_TOTAL_FILES: usize = 512;
    let current_total = kept_total + unused_recent.len();
    if current_total > MAX_TOTAL_FILES {
        let mut need_drop = current_total - MAX_TOTAL_FILES;
        unused_recent.sort_by_key(|(t, _)| *t);
        for (_, p) in unused_recent {
            if need_drop == 0 {
                break;
            }
            if std::fs::remove_file(p).is_ok() {
                removed += 1;
                need_drop -= 1;
            }
        }
    }
    removed
}

// --- 系统文件图标提取与缓存 ---
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconInsertOutcome {
    Unchanged,
    Inserted,
    Updated,
}

pub struct IconCache {
    cache: HashMap<String, (u64, Image)>,
    fallback: Option<Image>,
}

impl IconCache {
    pub fn new() -> Self {
        Self {
            cache: HashMap::new(),
            fallback: None,
        }
    }

    pub fn snapshot_fingerprints(&self) -> HashMap<String, u64> {
        self.cache.iter().map(|(k, (fp, _))| (k.clone(), *fp)).collect()
    }

    pub fn insert_raw_with_fp(&mut self, key: String, fp: u64, raw: RawRgba) -> IconInsertOutcome {
        if let Some((old_fp, img)) = self.cache.get_mut(&key) {
            if *old_fp == fp {
                return IconInsertOutcome::Unchanged;
            }
            *old_fp = fp;
            *img = raw.into_slint_image();
            return IconInsertOutcome::Updated;
        }
        self.cache.insert(key, (fp, raw.into_slint_image()));
        IconInsertOutcome::Inserted
    }

    pub fn get_icon(&mut self, primary_path: &str, fallback_path: &str, is_dir: bool) -> Image {
        let (key, target, use_attrs) = resolve_icon_key_and_target(primary_path, fallback_path, is_dir);

        if let Some((_, img)) = self.cache.get(&key) {
            return img.clone();
        }

        let (fp, result) = match load_or_extract_icon_raw_with_fp(&key, &target, use_attrs, is_dir) {
            Some((fp, raw)) => (fp, raw.into_slint_image()),
            None => (0, self.default_blank()),
        };
        self.cache.insert(key, (fp, result.clone()));
        result
    }

    fn default_blank(&mut self) -> Image {
        if let Some(ref f) = self.fallback {
            return f.clone();
        }
        let data = vec![0u8; 48 * 48 * 4];
        let buf = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(&data, 48, 48);
        let img = Image::from_rgba8(buf);
        self.fallback = Some(img.clone());
        img
    }
}

fn has_opaque_pixels(pixels: &[u8]) -> bool {
    pixels.chunks_exact(4).any(|px| px[3] > 8)
}

fn resolve_lnk_icon_and_target(lnk_path: &Path) -> (Option<(String, i32)>, String) {
    let _com = ComGuard::new();
    unsafe {
        let Ok(link): Result<IShellLinkW, _> =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
        else {
            return (None, String::new());
        };
        let Ok(pf): Result<IPersistFile, _> = link.cast() else {
            return (None, String::new());
        };
        let w_path = to_wide(&lnk_path.to_string_lossy());
        if pf.Load(PCWSTR(w_path.as_ptr()), STGM_READ).is_err() {
            return (None, String::new());
        }

        let mut icon_buf = vec![0u16; MAX_PATH as usize * 2];
        let mut icon_index: i32 = 0;
        let icon_loc = if link
            .GetIconLocation(&mut icon_buf, &mut icon_index)
            .is_ok()
        {
            let raw = from_wide_buf(&icon_buf);
            let cleaned = raw.trim().trim_matches('"').trim();
            if cleaned.is_empty() {
                None
            } else {
                Some((expand_env_vars(cleaned), icon_index))
            }
        } else {
            None
        };

        let mut target_buf = vec![0u16; MAX_PATH as usize * 2];
        let _ = link.GetPath(&mut target_buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32);
        let mut target = from_wide_buf(&target_buf);
        if target.is_empty() {
            let _ = link.GetPath(&mut target_buf, std::ptr::null_mut(), 0);
            target = from_wide_buf(&target_buf);
        } else {
            target = expand_env_vars(&target);
        }

        (icon_loc, target)
    }
}

fn resolve_url_icon_location(url_path: &Path) -> Option<(String, i32)> {
    let bytes = std::fs::read(url_path).ok()?;
    let text = if bytes.starts_with(&[0xff, 0xfe]) {
        let u16s: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };

    let mut icon_file = String::new();
    let mut icon_index: i32 = 0;
    for line in text.lines() {
        let s = line.trim();
        if s.is_empty() || s.starts_with(';') || s.starts_with('#') || s.starts_with('[') {
            continue;
        }
        if let Some((k, v)) = s.split_once('=') {
            let key = k.trim();
            let val = v.trim().trim_matches('"').trim();
            if key.eq_ignore_ascii_case("iconfile") && !val.is_empty() {
                icon_file = expand_env_vars(val);
            } else if key.eq_ignore_ascii_case("iconindex") {
                if let Ok(idx) = val.parse::<i32>() {
                    icon_index = idx;
                }
            }
        }
    }

    if icon_file.is_empty() {
        None
    } else {
        Some((icon_file, icon_index))
    }
}

fn extract_icon_by_location(icon_path: &str, icon_index: i32) -> Option<RawRgba> {
    let trimmed = icon_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let w_path = to_wide(trimmed);
    let mut hicon = HICON::default();
    let hr = unsafe { SHDefExtractIconW(PCWSTR(w_path.as_ptr()), icon_index, 0, Some(&mut hicon), None, 96) };
    if hr != S_OK || hicon.is_invalid() {
        if !hicon.is_invalid() {
            unsafe {
                let _ = DestroyIcon(hicon);
            }
        }
        return None;
    }
    let raw = unsafe { hicon_to_rgba(hicon) };
    unsafe {
        let _ = DestroyIcon(hicon);
    }
    let (w, h, pixels) = raw?;
    if !has_opaque_pixels(&pixels) {
        return None;
    }
    Some(RawRgba {
        width: w,
        height: h,
        pixels,
    })
}

fn extract_icon_raw_for_lnk_resolved(
    lnk_path: &str,
    icon_loc: Option<(String, i32)>,
    target_path: String,
) -> Option<RawRgba> {
    let norm_target = normalize_target_path(&target_path);
    let target_exists = !target_path.is_empty() && Path::new(&target_path).exists();

    let use_custom_first = match icon_loc.as_ref() {
        Some((p, idx)) => *idx != 0 || normalize_target_path(p) != norm_target || !target_exists,
        None => false,
    };

    if use_custom_first {
        if let Some((ref icon_path, icon_index)) = icon_loc {
            if let Some(raw) = extract_icon_by_location(icon_path, icon_index) {
                return Some(raw);
            }
            if icon_index == 0 && Path::new(icon_path).exists() {
                if let Some(raw) = extract_icon_raw_via_shell(icon_path, false, false) {
                    return Some(raw);
                }
            }
        }
    }

    if target_exists {
        let target_is_dir = Path::new(&target_path).is_dir();
        if !target_is_dir && is_direct_icon_container(&target_path) {
            if let Some(raw) = extract_icon_by_location(&target_path, 0) {
                return Some(raw);
            }
        }
        if let Some(raw) = extract_icon_raw_via_shell(&target_path, false, target_is_dir) {
            return Some(raw);
        }
    }

    if !use_custom_first {
        if let Some((ref icon_path, icon_index)) = icon_loc {
            if let Some(raw) = extract_icon_by_location(icon_path, icon_index) {
                return Some(raw);
            }
        }
    }

    extract_icon_raw_via_shell(lnk_path, false, false)
}

#[cfg(test)]
fn extract_icon_raw_for_lnk(lnk_path: &str) -> Option<RawRgba> {
    let (icon_loc, target_path) = resolve_lnk_icon_and_target(Path::new(lnk_path));
    extract_icon_raw_for_lnk_resolved(lnk_path, icon_loc, target_path)
}

fn extract_icon_raw_with_meta(
    target: &str,
    use_attrs: bool,
    is_dir: bool,
    meta: ResolvedIconTarget,
) -> Option<RawRgba> {
    if !use_attrs && !is_dir {
        match meta {
            ResolvedIconTarget::Lnk {
                icon_loc,
                target_path,
            } => {
                return extract_icon_raw_for_lnk_resolved(target, icon_loc, target_path);
            }
            ResolvedIconTarget::Url { icon_loc } => {
                if let Some((icon_path, icon_index)) = icon_loc {
                    if let Some(raw) = extract_icon_by_location(&icon_path, icon_index) {
                        return Some(raw);
                    }
                }
            }
            ResolvedIconTarget::Other => {
                if is_direct_icon_container(target) {
                    if let Some(raw) = extract_icon_by_location(target, 0) {
                        return Some(raw);
                    }
                }
            }
        }
    }
    extract_icon_raw_via_shell(target, use_attrs, is_dir)
}

fn extract_icon_raw_via_shell(path: &str, use_attrs: bool, is_dir: bool) -> Option<RawRgba> {
    let _com = ComGuard::new();
    let w_path = to_wide(path);
    let attrs = if is_dir { 0x10 } else { 0x80 }; // FILE_ATTRIBUTE_DIRECTORY / NORMAL
    let mut sfi = SHFILEINFOW::default();

    unsafe {
        let mut flags = SHGFI_SYSICONINDEX;
        if use_attrs {
            flags |= SHGFI_USEFILEATTRIBUTES;
        }
        let res = SHGetFileInfoW(
            PCWSTR(w_path.as_ptr()),
            windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(attrs),
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags,
        );
        if res != 0 {
            // 优先提取 256x256 JUMBO 高分图标，若为旧程序左上角小图标（内容 <= 64px）则回退 EXTRALARGE
            if let Ok(list) = SHGetImageList::<IImageList>(SHIL_JUMBO as i32) {
                if let Ok(hicon) = list.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0) {
                    let raw = hicon_to_rgba(hicon);
                    let _ = DestroyIcon(hicon);
                    if let Some((w, h, pixels)) = raw {
                        if let Some(img) = upscale_or_trim_jumbo_icon_raw(w, h, pixels) {
                            return Some(img);
                        }
                    }
                }
            }
            if let Ok(list) = SHGetImageList::<IImageList>(SHIL_EXTRALARGE as i32) {
                if let Ok(hicon) = list.GetIcon(sfi.iIcon, ILD_TRANSPARENT.0) {
                    let raw = hicon_to_rgba(hicon);
                    let _ = DestroyIcon(hicon);
                    if let Some((w, h, pixels)) = raw {
                        return Some(RawRgba {
                            width: w,
                            height: h,
                            pixels,
                        });
                    }
                }
            }
        }

        // Fallback: SHGFI_ICON | SHGFI_LARGEICON
        let mut sfi2 = SHFILEINFOW::default();
        let mut flags2 = SHGFI_ICON | SHGFI_LARGEICON;
        if use_attrs {
            flags2 |= SHGFI_USEFILEATTRIBUTES;
        }
        let res2 = SHGetFileInfoW(
            PCWSTR(w_path.as_ptr()),
            windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(attrs),
            Some(&mut sfi2),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            flags2,
        );
        if res2 != 0 && !sfi2.hIcon.is_invalid() {
            let raw = hicon_to_rgba(sfi2.hIcon);
            let _ = DestroyIcon(sfi2.hIcon);
            if let Some((w, h, pixels)) = raw {
                return Some(RawRgba {
                    width: w,
                    height: h,
                    pixels,
                });
            }
        }
    }
    None
}

fn upscale_or_trim_jumbo_icon_raw(w: u32, h: u32, pixels: Vec<u8>) -> Option<RawRgba> {
    if w == 0 || h == 0 {
        return None;
    }
    let mut min_x = w;
    let mut min_y = h;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut has_opaque = false;

    for y in (0..h).step_by(2) {
        let row_off = (y * w * 4) as usize;
        for x in (0..w).step_by(2) {
            let alpha = pixels[row_off + (x as usize) * 4 + 3];
            if alpha > 8 {
                has_opaque = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    if !has_opaque {
        return None;
    }
    let bw = max_x - min_x + 1;
    let bh = max_y - min_y + 1;
    if bw.max(bh) <= 64 {
        return None;
    }

    let rgba_img = image::RgbaImage::from_raw(w, h, pixels)?;
    let resized = image::imageops::resize(&rgba_img, 96, 96, image::imageops::FilterType::Triangle);
    Some(RawRgba {
        width: 96,
        height: 96,
        pixels: resized.into_raw(),
    })
}

unsafe fn hicon_to_rgba(hicon: HICON) -> Option<(u32, u32, Vec<u8>)> {
    let mut icon_info = ICONINFO::default();
    if GetIconInfo(hicon, &mut icon_info).is_err() {
        return None;
    }

    let hbm_color = icon_info.hbmColor;
    let hbm_mask = icon_info.hbmMask;

    let mut result = None;
    if !hbm_color.is_invalid() {
        let mut bmp = BITMAP::default();
        if GetObjectW(
            hbm_color,
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bmp as *mut _ as *mut _),
        ) > 0
        {
            let w = bmp.bmWidth;
            let h = bmp.bmHeight.abs();
            if w > 0 && h > 0 {
                let hdc = CreateCompatibleDC(None);
                let mut bmi = BITMAPINFO {
                    bmiHeader: BITMAPINFOHEADER {
                        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                        biWidth: w,
                        biHeight: -h, // top-down
                        biPlanes: 1,
                        biBitCount: 32,
                        biCompression: BI_RGB.0,
                        ..Default::default()
                    },
                    ..Default::default()
                };
                let mut pixels = vec![0u8; (w * h * 4) as usize];
                let lines = GetDIBits(
                    hdc,
                    hbm_color,
                    0,
                    h as u32,
                    Some(pixels.as_mut_ptr() as *mut _),
                    &mut bmi,
                    DIB_RGB_COLORS,
                );
                if lines > 0 {
                    let mut has_alpha = false;
                    for px in pixels.chunks_exact_mut(4) {
                        px.swap(0, 2); // BGRA -> RGBA
                        if px[3] != 0 {
                            has_alpha = true;
                        }
                    }
                    if !has_alpha && !hbm_mask.is_invalid() {
                        let mut mask_pixels = vec![0u8; (w * h * 4) as usize];
                        if GetDIBits(
                            hdc,
                            hbm_mask,
                            0,
                            h as u32,
                            Some(mask_pixels.as_mut_ptr() as *mut _),
                            &mut bmi,
                            DIB_RGB_COLORS,
                        ) > 0
                        {
                            for (px, m) in pixels.chunks_exact_mut(4).zip(mask_pixels.chunks_exact(4)) {
                                // 掩码黑色 (0) 表示不透明前景
                                px[3] = if m[0] == 0 { 255 } else { 0 };
                            }
                        }
                    }
                    result = Some((w as u32, h as u32, pixels));
                }
                let _ = DeleteDC(hdc);
            }
        }
    }

    if !hbm_color.is_invalid() {
        let _ = DeleteObject(hbm_color);
    }
    if !hbm_mask.is_invalid() {
        let _ = DeleteObject(hbm_mask);
    }
    let _ = HBITMAP::default();
    result
}

fn apply_window_icon(hwnd: HWND) {
    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else {
            return;
        };
        let hinst = HINSTANCE::from(hinst);
        if let Ok(big) = LoadImageW(
            hinst,
            PCWSTR(1usize as *const u16),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXICON),
            GetSystemMetrics(SM_CYICON),
            LR_DEFAULTCOLOR | LR_SHARED,
        ) {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_BIG as usize),
                LPARAM(big.0 as isize),
            );
        }
        if let Ok(small) = LoadImageW(
            hinst,
            PCWSTR(1usize as *const u16),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR | LR_SHARED,
        ) {
            let _ = SendMessageW(
                hwnd,
                WM_SETICON,
                WPARAM(ICON_SMALL as usize),
                LPARAM(small.0 as isize),
            );
        }
    }
}

// --- Win11 DWM 原生圆角与暗色外观适配 ---
pub fn apply_window_visual_effects(hwnd: HWND) {
    apply_window_icon(hwnd);
    unsafe {
        let dark = BOOL(1);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const _ as *const _,
            std::mem::size_of::<BOOL>() as u32,
        );

        let corner = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of_val(&corner) as u32,
        );
    }
}

// --- 窗口置顶、工作区探测与移动控制 ---
pub fn set_stay_on_top(hwnd: HWND, on_top: bool) {
    unsafe {
        let target = if on_top { HWND_TOPMOST } else { HWND_NOTOPMOST };
        let _ = SetWindowPos(
            hwnd,
            target,
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
        let ex = GetWindowLongW(hwnd, GWL_EXSTYLE);
        let new_ex = if on_top {
            (ex | (WS_EX_TOOLWINDOW.0 as i32)) & !(WS_EX_APPWINDOW.0 as i32)
        } else {
            (ex & !(WS_EX_TOOLWINDOW.0 as i32)) | (WS_EX_APPWINDOW.0 as i32)
        };
        if new_ex != ex {
            let _ = SetWindowLongW(hwnd, GWL_EXSTYLE, new_ex);
        }
    }
}

pub fn has_tool_window_style(hwnd: HWND) -> bool {
    unsafe { (GetWindowLongW(hwnd, GWL_EXSTYLE) & (WS_EX_TOOLWINDOW.0 as i32)) != 0 }
}

pub fn move_window_pos(hwnd: HWND, x: i32, y: i32) {
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            HWND(std::ptr::null_mut()),
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOACTIVATE | windows::Win32::UI::WindowsAndMessaging::SWP_NOZORDER,
        );
    }
}

pub fn activate_window_hwnd(hwnd: HWND) {
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        } else {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }
        let _ = SetForegroundWindow(hwnd);
    }
}

pub fn get_window_rect(hwnd: HWND) -> Option<(i32, i32, i32, i32)> {
    let mut r = RECT::default();
    unsafe {
        if GetWindowRect(hwnd, &mut r).is_ok() {
            Some((r.left, r.top, r.right - r.left, r.bottom - r.top))
        } else {
            None
        }
    }
}

pub fn is_window_minimized(hwnd: HWND) -> bool {
    unsafe { IsIconic(hwnd).as_bool() }
}

pub fn get_work_area(hwnd: Option<HWND>) -> (i32, i32, i32, i32) {
    unsafe {
        let hmon = MonitorFromWindow(
            hwnd.unwrap_or(HWND(std::ptr::null_mut())),
            MONITOR_DEFAULTTONEAREST,
        );
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let r = mi.rcWork;
            (r.left, r.top, r.right - r.left, r.bottom - r.top)
        } else {
            (0, 0, 1920, 1040)
        }
    }
}

pub fn get_system_scale_factor() -> f32 {
    unsafe {
        let hdc = GetDC(HWND(std::ptr::null_mut()));
        if hdc.0.is_null() {
            return 1.0;
        }
        let dpi = GetDeviceCaps(hdc, LOGPIXELSX);
        let _ = ReleaseDC(HWND(std::ptr::null_mut()), hdc);
        if dpi > 0 {
            (dpi as f32 / 96.0).clamp(1.0, 4.0)
        } else {
            1.0
        }
    }
}

pub fn get_cursor_pos() -> (i32, i32) {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    (pt.x, pt.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_broken_items_conservative() {
        let existing = std::env::current_exe().unwrap();
        let existing_str = existing.to_string_lossy().into_owned();
        let fake_storage = format!(r"C:\__desktophub_nonexistent_dir_{}\a.lnk", std::process::id());
        let fake_target = format!(r"C:\__desktophub_nonexistent_dir_{}\app.exe", std::process::id());

        let mk = |id: i64, name: &str, orig: &str, itype: &str, stor: &str, target: &str| ItemRecord {
            id,
            category_id: 1,
            name: name.to_string(),
            original_name: orig.to_string(),
            item_type: itype.to_string(),
            original_desktop_path: orig.to_string(),
            current_storage_path: stor.to_string(),
            target_exec_path: target.to_string(),
            click_count: 0,
            sort_order: 1,
            status: 1,
            category_name: "开发工具".to_string(),
        };

        let items = vec![
            mk(1, "MissingStorage", "m.lnk", "shortcut", &fake_storage, &existing_str),
            mk(2, "MissingTarget", "t.lnk", "shortcut", &existing_str, &fake_target),
            mk(3, "WebLink", "w.url", "shortcut", &existing_str, "https://example.com"),
            mk(4, "UwpApp", "u.lnk", "shortcut", &existing_str, "shell:AppsFolder\\App!Id"),
            mk(5, "ValidApp", "v.lnk", "shortcut", &existing_str, &existing_str),
        ];

        let broken = detect_broken_items(&items);
        let ids: Vec<i64> = broken.iter().map(|b| b.id).collect();
        assert_eq!(ids, vec![1, 2]);
    }

    #[test]
    fn test_resolve_icon_key_prefers_existing_lnk() {
        let existing_exe = std::env::current_exe().unwrap();
        let existing_exe_str = existing_exe.to_string_lossy().into_owned();
        let tmp_lnk = std::env::temp_dir().join(format!(
            "desktophub_icon_key_test_{}.lnk",
            std::process::id()
        ));
        std::fs::write(&tmp_lnk, b"").unwrap();
        let tmp_lnk_str = tmp_lnk.to_string_lossy().into_owned();

        let (key, target, use_attrs) =
            resolve_icon_key_and_target(&existing_exe_str, &tmp_lnk_str, false);

        let _ = std::fs::remove_file(&tmp_lnk);
        assert_eq!(key, format!("lnk:{}", tmp_lnk_str.to_lowercase()));
        assert_eq!(target, tmp_lnk_str);
        assert!(!use_attrs);
    }

    #[test]
    fn test_extract_icon_by_location_shell32() {
        let icon_path = expand_env_vars(r"%SystemRoot%\System32\SHELL32.dll");
        let raw = extract_icon_by_location(&icon_path, 9).expect("should extract shell32 icon");
        assert_eq!(raw.width, 96);
        assert_eq!(raw.height, 96);
        assert_eq!(raw.pixels.len(), 96 * 96 * 4);
        assert!(has_opaque_pixels(&raw.pixels));
    }

    #[test]
    fn test_extract_local_shortcuts_if_present() {
        for p in [
            r"C:\Users\Administrator\Documents\DesktopHub\Storage\Shortcuts\娱乐休闲\抖音.lnk",
            r"C:\Users\Administrator\Documents\DesktopHub\Storage\Shortcuts\娱乐休闲\Telegram.lnk",
            r"C:\Users\Alex\Documents\DesktopHub\Storage\Shortcuts\办公通讯\LiteOffice.lnk",
        ] {
            if Path::new(p).exists() {
                let raw = extract_icon_raw_for_lnk(p)
                    .unwrap_or_else(|| panic!("failed to extract icon for {p}"));
                assert!(raw.width > 0 && raw.height > 0);
                assert!(has_opaque_pixels(&raw.pixels));
            }
        }
    }

    #[test]
    fn test_icon_fingerprint_tracks_lnk_target_changes() {
        let tmp = std::env::temp_dir();
        let pid = std::process::id();
        let target_path = tmp.join(format!("desktophub_fp_target_{pid}.exe"));
        let lnk_path = tmp.join(format!("desktophub_fp_link_{pid}.lnk"));

        std::fs::write(&target_path, b"old-binary-payload").unwrap();
        {
            let _com = ComGuard::new();
            unsafe {
                let link: IShellLinkW =
                    CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
                let w_target = to_wide(&target_path.to_string_lossy());
                link.SetPath(PCWSTR(w_target.as_ptr())).unwrap();
                let pf: IPersistFile = link.cast().unwrap();
                let w_lnk = to_wide(&lnk_path.to_string_lossy());
                pf.Save(PCWSTR(w_lnk.as_ptr()), BOOL(1)).unwrap();
            }
        }

        let target_str = target_path.to_string_lossy().into_owned();
        let lnk_str = lnk_path.to_string_lossy().into_owned();
        let (key, resolved_target, use_attrs) =
            resolve_icon_key_and_target(&target_str, &lnk_str, false);

        let fp1 = compute_icon_fingerprint(&key, &resolved_target, use_attrs, false);
        std::fs::write(&target_path, b"updated-binary-payload-v2").unwrap();
        let fp2 = compute_icon_fingerprint(&key, &resolved_target, use_attrs, false);

        let _ = std::fs::remove_file(&lnk_path);
        let _ = std::fs::remove_file(&target_path);

        assert_ne!(fp1, 0);
        assert_ne!(fp1, fp2);
    }

    #[test]
    fn test_icon_cache_insert_outcome_transitions() {
        let mut cache = IconCache::new();
        let mk_raw = |v: u8| RawRgba {
            width: 2,
            height: 2,
            pixels: vec![v; 2 * 2 * 4],
        };

        assert_eq!(
            cache.insert_raw_with_fp("k1".to_string(), 100, mk_raw(1)),
            IconInsertOutcome::Inserted
        );
        assert_eq!(
            cache.insert_raw_with_fp("k1".to_string(), 100, mk_raw(1)),
            IconInsertOutcome::Unchanged
        );
        assert_eq!(
            cache.insert_raw_with_fp("k1".to_string(), 200, mk_raw(2)),
            IconInsertOutcome::Updated
        );

        let fps = cache.snapshot_fingerprints();
        assert_eq!(fps.get("k1"), Some(&200));
    }
}

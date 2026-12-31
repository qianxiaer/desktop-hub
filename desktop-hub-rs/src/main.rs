#![windows_subsystem = "windows"]

mod db;
mod theme;
mod updater;
mod tray_ipc;
mod win_sys;

use crate::db::{Category, Database, ItemRecord};
use crate::theme::{
    find_bg_preset, find_theme, icon_svg_path, panel_colors, rgb, BG_GRADIENT_PRESETS,
    PRESET_ICONS, THEME_PRESETS,
};
use crate::tray_ipc::{
    acquire_single_instance, hotkey_label, remove_tray_icon, set_tray_top_docked, spawn_tray_thread,
    update_global_hotkey, AppEvent,
};
use crate::win_sys::{
    activate_window_hwnd, apply_window_visual_effects, archive_item, build_desktop_item_info,
    copy_to_clipboard, detect_broken_items, ensure_desktop_shortcut_on_first_launch,
    get_autostart_state, get_cursor_pos, get_desktop_dirs_signature, get_storage_base_dir,
    get_system_scale_factor, get_window_rect, get_work_area, has_tool_window_style,
    is_window_minimized, launch_item_with_mode, load_or_extract_icon_raw_if_changed,
    load_or_extract_icon_raw_with_fp, load_scaled_wallpaper, load_scaled_wallpaper_raw,
    move_window_pos, open_in_explorer, pick_image_file, prune_icon_cache,
    resolve_icon_key_and_target, restore_item, scan_and_clean_desktop_items, send_to_trash,
    set_autostart_state, shell_open_async, sync_autostart_if_needed, BrokenItemInfo, CleanReport,
    DesktopItemInfo, IconCache, IconInsertOutcome, RawRgba,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use slint::winit_030::winit::event::WindowEvent;
use slint::winit_030::winit::platform::windows::WindowExtWindows;
use slint::winit_030::winit::window::WindowLevel;
use slint::winit_030::{EventResult, WinitWindowAccessor};
use slint::{ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;

slint::include_modules!();

enum PendingTrashTarget {
    Card(ItemRecord),
    Inbox(DesktopItemInfo),
}

struct AppState {
    db: Database,
    icons: IconCache,
    categories: Vec<Category>,
    current_category_id: Option<i64>,
    cards: Vec<ItemRecord>,
    all_desktop_items: Vec<DesktopItemInfo>,
    filtered_inbox_indices: Vec<usize>,
    checked_paths: HashSet<String>,
    search_keyword: String,
    drawer_filter: String,
    new_cat_icon: String,
    pending_trash_target: Option<PendingTrashTarget>,
    broken_items: Vec<BrokenItemInfo>,
    pending_dropped_paths: Vec<PathBuf>,
    auto_clean_duplicates: bool,
    saved_win_size: (f32, f32),
    is_drawer_visible: bool,

    // 窗口拖拽 & 吸顶状态
    is_top_docked: bool,
    dock_normal_x: i32,
    drag_offset: Option<(i32, i32)>,
    dock_anim: Option<DockAnim>,
    dock_leave_deadline: Option<Instant>,
    dock_suppress_until: Option<Instant>,
    dock_auto_hide_grace_until: Option<Instant>,
    is_hidden_to_tray: bool,
    startup_revealed: bool,
    user_toggled_drawer: bool,
    cached_wallpaper: RefCell<Option<(String, slint::Image)>>,
    anim_timer: Rc<Timer>,
    tip_clear_timer: Rc<Timer>,
    desktop_dirs_sig: Vec<(PathBuf, u128)>,
    last_sig_check: Option<Instant>,
    last_card_icon_check: Option<Instant>,
    inbox_scan_in_flight: Rc<Cell<bool>>,
    pending_force_scan: bool,
    pending_manual_tip: bool,
    async_scan_tx: mpsc::Sender<AsyncInboxPayload>,
    async_scan_timer: Rc<Timer>,
    updater: Arc<updater::UpdaterState>,
    update_info: Option<updater::UpdateInfo>,
    update_busy: bool,
}

enum UpdateEvent {
    Checked(Result<updater::UpdateInfo, String>, bool),
    Progress(u64, u64),
    Downloaded(Result<String, String>),
}

struct WarmupPayload {
    wallpaper: Option<(String, RawRgba)>,
    icons: Vec<(String, u64, RawRgba)>,
    desktop_items: Vec<DesktopItemInfo>,
    clean_report: CleanReport,
    sig: Vec<(PathBuf, u128)>,
    broken_items: Vec<BrokenItemInfo>,
}

struct AsyncInboxPayload {
    desktop_result: Option<(Vec<DesktopItemInfo>, CleanReport, Vec<(PathBuf, u128)>)>,
    desktop_icons: Vec<(String, u64, RawRgba)>,
    card_icons: Vec<(String, u64, RawRgba)>,
    notify_manual: bool,
}

struct DockAnim {
    start_y: i32,
    target_y: i32,
    start_time: Instant,
    duration_ms: u64,
}

fn get_hwnd(win: &MainWindow) -> Option<HWND> {
    let handle = win.window().window_handle();
    let Ok(wh) = handle.window_handle() else {
        return None;
    };
    match wh.as_raw() {
        RawWindowHandle::Win32(h) => Some(HWND(h.hwnd.get() as *mut _)),
        _ => None,
    }
}

fn refresh_theme(win: &MainWindow, state: &AppState) {
    refresh_theme_inner(win, state, true);
}

fn refresh_theme_inner(win: &MainWindow, state: &AppState, load_wallpaper_sync: bool) {
    let theme_key = state.db.get_setting("accent_theme", "sky");
    let glass = state.db.get_setting("glassmorphic", "0") == "1";
    let bg_mode = state.db.get_setting("bg_mode", "default");
    let bg_preset = state.db.get_setting("bg_preset_id", "aurora");
    let bg_img_path = state.db.get_setting("bg_image_path", "");
    let bg_opacity: f32 = state
        .db
        .get_setting("bg_overlay_opacity", "0.65")
        .parse()
        .unwrap_or(0.65);

    let th = find_theme(&theme_key);
    let bp = find_bg_preset(&bg_preset);
    if let Some(hwnd) = get_hwnd(win) {
        apply_window_visual_effects(hwnd);
    }
    let panels = panel_colors(glass, &bg_mode, th.accent);

    win.set_accent_color(rgb(th.accent));
    win.set_primary_color(rgb(th.primary));
    win.set_pressed_color(rgb(th.pressed));

    win.set_panel_window_bg(panels.window_bg);
    win.set_panel_title_bg(panels.title);
    win.set_panel_cat_bg(panels.cat);
    win.set_panel_drawer_bg(panels.drawer);
    win.set_panel_card_bg(panels.card);
    win.set_panel_card_hover_bg(panels.card_hover);
    win.set_panel_bottom_bg(panels.bottom);
    win.set_panel_popover_bg(panels.popover);
    win.set_panel_elevated_bg(panels.surface_elevated);
    win.set_border_subtle(panels.border_subtle);
    win.set_border_default(panels.border_default);
    win.set_accent_soft(panels.accent_soft);
    win.set_accent_border(panels.accent_border);

    win.set_bg_mode(SharedString::from(bg_mode.as_str()));
    win.set_bg_grad_c0(rgb(bp.c0));
    win.set_bg_grad_c1(rgb(bp.c1));
    win.set_bg_grad_c2(rgb(bp.c2));
    win.set_bg_overlay_opacity(bg_opacity);

    if bg_mode == "custom" && !bg_img_path.is_empty() {
        let cached_hit = {
            let cache = state.cached_wallpaper.borrow();
            cache
                .as_ref()
                .filter(|(p, _)| p == &bg_img_path)
                .map(|(_, img)| img.clone())
        };
        if let Some(img) = cached_hit {
            win.set_bg_wallpaper(img);
            win.set_has_wallpaper(true);
        } else if load_wallpaper_sync && Path::new(&bg_img_path).exists() {
            if let Some(img) = load_scaled_wallpaper(&bg_img_path, 1600, 1000) {
                *state.cached_wallpaper.borrow_mut() = Some((bg_img_path.clone(), img.clone()));
                win.set_bg_wallpaper(img);
                win.set_has_wallpaper(true);
            } else {
                *state.cached_wallpaper.borrow_mut() = None;
                win.set_has_wallpaper(false);
            }
        } else {
            if load_wallpaper_sync {
                *state.cached_wallpaper.borrow_mut() = None;
            }
            win.set_has_wallpaper(false);
        }
    } else {
        if bg_img_path.is_empty() {
            *state.cached_wallpaper.borrow_mut() = None;
        }
        win.set_has_wallpaper(false);
    }

    win.set_cur_theme_key(SharedString::from(th.key));
    win.set_cur_glass(glass);
    win.set_cur_autostart(get_autostart_state());
    win.set_cur_bg_mode(SharedString::from(bg_mode.as_str()));
    win.set_cur_bg_preset(SharedString::from(bp.key));
    let fname = if bg_img_path.is_empty() {
        "未选择图片文件".to_string()
    } else {
        Path::new(&bg_img_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("已选择图片")
            .to_string()
    };
    win.set_cur_bg_image_name(SharedString::from(fname));
    win.set_cur_bg_opacity(bg_opacity);
}

fn reload_categories(win: &MainWindow, state: &mut AppState) {
    state.categories = state.db.get_categories().unwrap_or_default();
    let models: Vec<CategoryModel> = state
        .categories
        .iter()
        .map(|c| CategoryModel {
            id: c.id as i32,
            name: SharedString::from(&c.name),
            icon_key: SharedString::from(&c.icon),
            icon_path: SharedString::from(icon_svg_path(&c.icon)),
            active_count: c.active_count as i32,
        })
        .collect();
    win.set_categories(ModelRc::new(VecModel::from(models)));
    win.set_selected_category_id(state.current_category_id.unwrap_or(-1) as i32);
}

fn reload_cards(win: &MainWindow, state: &mut AppState) {
    let items = if !state.search_keyword.is_empty() {
        state
            .db
            .search_items(&state.search_keyword, 1)
            .unwrap_or_default()
    } else {
        state
            .db
            .get_items_by_category(state.current_category_id, 1)
            .unwrap_or_default()
    };
    state.cards = items;

    let models: Vec<CardItemModel> = state
        .cards
        .iter()
        .map(|rec| {
            let is_dir = rec.item_type == "folder";
            let img = state
                .icons
                .get_icon(&rec.target_exec_path, &rec.current_storage_path, is_dir);
            CardItemModel {
                id: rec.id as i32,
                category_id: rec.category_id as i32,
                category_name: SharedString::from(&rec.category_name),
                name: SharedString::from(&rec.name),
                item_type: SharedString::from(&rec.item_type),
                click_count: rec.click_count as i32,
                icon: img,
            }
        })
        .collect();

    let total_archived = state.db.count_items(1).unwrap_or(0) as i32;
    win.set_cards(ModelRc::new(VecModel::from(models)));
    win.set_archived_total(total_archived);
    win.set_allow_card_drag(state.search_keyword.is_empty() && state.current_category_id.is_some());
}

fn render_inbox(win: &MainWindow, state: &mut AppState) {
    let kw = state.drawer_filter.to_lowercase();
    let mut indices = Vec::new();
    let mut models = Vec::new();
    let mut visible_checked_cnt = 0i32;

    for (idx, item) in state.all_desktop_items.iter().enumerate() {
        if !kw.is_empty()
            && !item.name.to_lowercase().contains(&kw)
            && !item.original_name.to_lowercase().contains(&kw)
        {
            continue;
        }
        let is_checked = state.checked_paths.contains(&item.path);
        if is_checked {
            visible_checked_cnt += 1;
        }
        let is_dir = item.item_type == "folder";
        let icon = state
            .icons
            .get_icon(&item.target_exec, &item.path, is_dir);
        let desc = match item.item_type.as_str() {
            "shortcut" => "快捷方式".to_string(),
            "folder" => "文件夹".to_string(),
            _ => format!("文件 ({} {})", item.suffix, item.size_str),
        };
        indices.push(idx);
        models.push(InboxItemModel {
            name: SharedString::from(&item.name),
            original_name: SharedString::from(&item.original_name),
            path: SharedString::from(&item.path),
            desc: SharedString::from(desc),
            checked: is_checked,
            icon,
        });
    }

    let visible_len = indices.len();
    state.filtered_inbox_indices = indices;
    win.set_inbox_items(ModelRc::new(VecModel::from(models)));
    win.set_inbox_total(state.all_desktop_items.len() as i32);
    win.set_checked_count(visible_checked_cnt);
    win.set_all_inbox_checked(visible_len > 0 && visible_checked_cnt as usize == visible_len);
}

fn apply_inbox_items(
    win: &MainWindow,
    state: &mut AppState,
    items: Vec<DesktopItemInfo>,
    report: CleanReport,
) {
    state.all_desktop_items = items;
    state.checked_paths.clear();
    render_inbox(win, state);

    let mut msgs = Vec::new();
    if !report.cleaned.is_empty() {
        let preview: String = report
            .cleaned
            .iter()
            .take(3)
            .map(|(n, _)| n.as_str())
            .collect::<Vec<_>>()
            .join("、");
        let suffix = if report.cleaned.len() > 3 {
            format!(" 等 {} 项", report.cleaned.len())
        } else {
            String::new()
        };
        if report.cleaned.len() == 1 && !report.cleaned[0].1.is_empty() {
            msgs.push(format!(
                "已自动清理 1 个重复桌面快捷方式（移入回收站）：{preview}（已在【{}】）",
                report.cleaned[0].1
            ));
        } else {
            msgs.push(format!(
                "已自动清理 {} 个重复桌面快捷方式（移入回收站）：{preview}{suffix}",
                report.cleaned.len()
            ));
        }
    }
    if !report.failed.is_empty() {
        let fail_p: String = report
            .failed
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join("、");
        msgs.push(format!("以下重复快捷方式未能清理（权限或占用）：{fail_p}"));
    }
    if !msgs.is_empty() {
        set_status_tip_timed(win, state, msgs.join("；"));
    }
}

fn set_status_tip_timed(win: &MainWindow, state: &AppState, msg: impl Into<SharedString>) {
    let text = msg.into();
    win.set_status_tip(text.clone());
    state.tip_clear_timer.stop();
    if !text.is_empty() {
        let ww = win.as_weak();
        state
            .tip_clear_timer
            .start(TimerMode::SingleShot, Duration::from_secs(4), move || {
                if let Some(w) = ww.upgrade() {
                    w.set_status_tip(SharedString::from(""));
                }
            });
    }
}

fn apply_broken_items(win: &MainWindow, state: &mut AppState, items: Vec<BrokenItemInfo>) {
    let models: Vec<BrokenItemModel> = items
        .iter()
        .map(|b| BrokenItemModel {
            id: b.id as i32,
            name: SharedString::from(&b.name),
            category_name: SharedString::from(&b.category_name),
            reason: SharedString::from(&b.reason),
        })
        .collect();
    win.set_broken_count(models.len() as i32);
    win.set_broken_items(ModelRc::new(VecModel::from(models)));
    state.broken_items = items;
}

fn trigger_async_desktop_scan(state: &mut AppState, force: bool, notify_manual: bool) {
    if !force && !state.startup_revealed {
        return;
    }
    if state.inbox_scan_in_flight.get() {
        if force {
            state.pending_force_scan = true;
            state.pending_manual_tip |= notify_manual;
        }
        return;
    }
    let (scan_desktop, check_card_icons) = if !force {
        if state
            .last_sig_check
            .is_some_and(|t| t.elapsed() < Duration::from_millis(1500))
        {
            return;
        }
        state.last_sig_check = Some(Instant::now());
        let sig_now = get_desktop_dirs_signature();
        let desktop_changed = sig_now != state.desktop_dirs_sig;
        let card_icon_check_due = state
            .last_card_icon_check
            .map_or(true, |t| t.elapsed() >= Duration::from_secs(15));
        if !desktop_changed && !card_icon_check_due {
            return;
        }
        (desktop_changed, card_icon_check_due)
    } else {
        state.last_sig_check = Some(Instant::now());
        (true, true)
    };

    if check_card_icons {
        state.last_card_icon_check = Some(Instant::now());
    }

    state.inbox_scan_in_flight.set(true);
    if !state.async_scan_timer.running() {
        state.async_scan_timer.restart();
    }
    let tx = state.async_scan_tx.clone();
    let known_fps = state.icons.snapshot_fingerprints();
    let shortcuts = if scan_desktop {
        state.db.get_active_shortcuts().unwrap_or_default()
    } else {
        Vec::new()
    };
    let archived_items = if check_card_icons {
        state.db.get_items_by_category(None, 1).unwrap_or_default()
    } else {
        Vec::new()
    };
    let auto_clean = state.auto_clean_duplicates;
    std::thread::spawn(move || {
        let mut desktop_icons = Vec::new();
        let desktop_result = if scan_desktop {
            let (desktop_items, clean_report) =
                scan_and_clean_desktop_items(&shortcuts, auto_clean);
            let mut seen_desktop = HashSet::new();
            for item in &desktop_items {
                let is_dir = item.item_type == "folder";
                let (key, target, use_attrs) =
                    resolve_icon_key_and_target(&item.target_exec, &item.path, is_dir);
                if seen_desktop.insert(key.clone()) {
                    let known = known_fps.get(&key).copied();
                    if let Some((fp, raw)) = load_or_extract_icon_raw_if_changed(
                        &key, &target, use_attrs, is_dir, known,
                    ) {
                        desktop_icons.push((key, fp, raw));
                    }
                }
            }
            let sig = get_desktop_dirs_signature();
            Some((desktop_items, clean_report, sig))
        } else {
            None
        };

        let mut card_icons = Vec::new();
        if check_card_icons {
            let mut seen_cards = HashSet::new();
            for rec in &archived_items {
                let is_dir = rec.item_type == "folder";
                let (key, target, use_attrs) = resolve_icon_key_and_target(
                    &rec.target_exec_path,
                    &rec.current_storage_path,
                    is_dir,
                );
                if seen_cards.insert(key.clone()) {
                    let known = known_fps.get(&key).copied();
                    if let Some((fp, raw)) = load_or_extract_icon_raw_if_changed(
                        &key, &target, use_attrs, is_dir, known,
                    ) {
                        card_icons.push((key, fp, raw));
                    }
                }
            }
        }

        let _ = tx.send(AsyncInboxPayload {
            desktop_result,
            desktop_icons,
            card_icons,
            notify_manual,
        });
    });
}

fn handle_launch_card(win: &MainWindow, state: &mut AppState, item_id: i64, as_admin: bool) {
    let Some(rec) = state.cards.iter().find(|r| r.id == item_id).cloned() else {
        return;
    };
    match launch_item_with_mode(&rec, &state.db, as_admin) {
        Ok(_) => {
            let prefix = if as_admin { "已提权启动: " } else { "已启动: " };
            set_status_tip_timed(win, state, format!("{prefix}{}", rec.name));
            if state.current_category_id.is_none() && state.search_keyword.is_empty() {
                reload_cards(win, state);
            }
            if state.is_top_docked {
                dock_force_hide_slide_up(win, state);
            }
        }
        Err(e) => set_status_tip_timed(win, state, format!("启动失败: {e}")),
    }
}

fn refresh_cards_and_async_inbox(win: &MainWindow, state: &mut AppState) {
    reload_categories(win, state);
    reload_cards(win, state);
    trigger_async_desktop_scan(state, true, false);
}

fn refresh_all(win: &MainWindow, state: &mut AppState) {
    refresh_cards_and_async_inbox(win, state);
}

fn start_dock_slide(win: &MainWindow, state: &mut AppState, target_y: i32) {
    let Some(hwnd) = get_hwnd(win) else {
        return;
    };
    let Some((_, cur_y, _, _)) = get_window_rect(hwnd) else {
        return;
    };
    if cur_y == target_y {
        state.dock_anim = None;
        return;
    }
    state.dock_anim = Some(DockAnim {
        start_y: cur_y,
        target_y,
        start_time: Instant::now(),
        duration_ms: 180,
    });
    if !state.anim_timer.running() {
        state.anim_timer.restart();
    }
}

fn dock_show_slide_down(win: &MainWindow, state: &mut AppState) {
    if !state.is_top_docked {
        return;
    }
    state.dock_leave_deadline = None;
    let Some(hwnd) = get_hwnd(win) else {
        return;
    };
    if state.is_hidden_to_tray || is_window_minimized(hwnd) {
        let _ = win.show();
        state.is_hidden_to_tray = false;
        activate_window_hwnd(hwnd);
    }
    apply_top_dock_window_flags(win, hwnd, true);
    let (_, wy, _, _) = get_work_area(Some(hwnd));
    start_dock_slide(win, state, wy);
    trigger_async_desktop_scan(state, false, false);
}

fn dock_hide_slide_up(win: &MainWindow, state: &mut AppState) {
    if !state.is_top_docked {
        return;
    }
    if win.get_show_settings_modal()
        || win.get_show_icon_picker()
        || win.get_show_rename_modal()
        || win.get_show_broken_modal()
        || !win.get_menu_mode().is_empty()
        || win.get_is_dragging_card()
    {
        state.dock_leave_deadline = Some(Instant::now() + Duration::from_millis(500));
        return;
    }
    let Some(hwnd) = get_hwnd(win) else {
        return;
    };
    let Some((wx, wy, ww, wh)) = get_window_rect(hwnd) else {
        return;
    };
    let (cx, cy) = get_cursor_pos();
    if cx >= wx && cx <= wx + ww && cy >= wy && cy <= wy + wh {
        return;
    }
    let (_, screen_top, _, _) = get_work_area(Some(hwnd));
    let target_y = screen_top - wh + 4;
    start_dock_slide(win, state, target_y);
}

fn dock_force_hide_slide_up(win: &MainWindow, state: &mut AppState) {
    if !state.is_top_docked {
        return;
    }
    state.dock_leave_deadline = None;
    state.dock_suppress_until = Some(Instant::now() + Duration::from_millis(750));
    let Some(hwnd) = get_hwnd(win) else {
        return;
    };
    let Some((_, _, _, wh)) = get_window_rect(hwnd) else {
        return;
    };
    let (_, screen_top, _, _) = get_work_area(Some(hwnd));
    let target_y = screen_top - wh + 4;
    start_dock_slide(win, state, target_y);
}

fn is_self_or_storage_path(p: &Path) -> bool {
    let storage = get_storage_base_dir();
    let canon = p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    if let Ok(sc) = storage.canonicalize() {
        if canon.starts_with(&sc) {
            return true;
        }
    }
    if canon == storage {
        return true;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Ok(ec) = exe.canonicalize() {
            if canon == ec {
                return true;
            }
        }
    }
    false
}

fn archive_dropped_paths(win: &MainWindow, state: &mut AppState, paths: &[PathBuf], cat_id: i64) {
    let Some(cat) = state.categories.iter().find(|c| c.id == cat_id).cloned() else {
        return;
    };
    let mut ok_cnt = 0usize;
    let mut fail_cnt = 0usize;
    for p in paths {
        if !p.exists() || is_self_or_storage_path(p) {
            fail_cnt += 1;
            continue;
        }
        if let Some(info) = build_desktop_item_info(p) {
            if archive_item(&info, &cat, &state.db).is_ok() {
                ok_cnt += 1;
            } else {
                fail_cnt += 1;
            }
        } else {
            fail_cnt += 1;
        }
    }
    if ok_cnt > 0 {
        refresh_cards_and_async_inbox(win, state);
        if fail_cnt > 0 {
            set_status_tip_timed(
                win,
                state,
                format!("已拖入收纳 {ok_cnt} 项到【{}】（{fail_cnt} 项跳过或被占用）", cat.name),
            );
        } else {
            set_status_tip_timed(win, state, format!("已拖入收纳 {ok_cnt} 项到【{}】", cat.name));
        }
    } else if fail_cnt > 0 {
        set_status_tip_timed(win, state, "拖入收纳失败：文件不可访问或属于软件自身目录");
    }
}

fn apply_top_dock_window_flags(win: &MainWindow, hwnd: HWND, on_top: bool) {
    set_tray_top_docked(on_top);
    win.window().with_winit_window(|ww| {
        ww.set_skip_taskbar(on_top);
        ww.set_window_level(if on_top {
            WindowLevel::AlwaysOnTop
        } else {
            WindowLevel::Normal
        });
    });
    crate::win_sys::set_stay_on_top(hwnd, on_top);
}

const DEFAULT_WIN_W: f32 = 1120.0;
const DEFAULT_WIN_H: f32 = 700.0;
const MIN_WIN_W: f32 = 860.0;
const MIN_WIN_H: f32 = 540.0;
const MAX_WIN_W: f32 = 2400.0;
const MAX_WIN_H: f32 = 1440.0;

fn fit_window_logical_size(
    desired_w: f32,
    desired_h: f32,
    work_w_px: i32,
    work_h_px: i32,
    scale_factor: f32,
) -> (f32, f32) {
    let sf = if scale_factor.is_finite() && scale_factor > 0.5 {
        scale_factor
    } else {
        1.0
    };
    let work_lw = (work_w_px as f32 / sf).floor().max(640.0);
    let work_lh = (work_h_px as f32 / sf).floor().max(480.0);
    let max_lw = (work_lw - 40.0).max(work_lw * 0.92).min(work_lw).floor();
    let max_lh = (work_lh - 32.0).max(work_lh * 0.92).min(work_lh).floor();
    let eff_min_w = MIN_WIN_W.min(max_lw);
    let eff_min_h = MIN_WIN_H.min(max_lh);
    (
        desired_w.clamp(eff_min_w, max_lw),
        desired_h.clamp(eff_min_h, max_lh),
    )
}

fn configure_startup_hwnd(win: &MainWindow, st: &mut AppState, is_autostart: bool) {
    let Some(hwnd) = get_hwnd(win) else {
        return;
    };
    apply_window_visual_effects(hwnd);
    let (wx, wy, ww, wh) = get_work_area(Some(hwnd));
    let wsf = win.window().scale_factor();
    let sf = if wsf.is_finite() && wsf > 0.5 {
        wsf
    } else {
        get_system_scale_factor()
    };
    let (fit_lw, fit_lh) =
        fit_window_logical_size(st.saved_win_size.0, st.saved_win_size.1, ww, wh, sf);
    let target_pw = (fit_lw * sf).round() as i32;
    let target_ph = (fit_lh * sf).round() as i32;
    if let Some((_, _, cur_w, cur_h)) = get_window_rect(hwnd) {
        if cur_w > ww
            || cur_h > wh
            || (cur_w - target_pw).abs() > 4
            || (cur_h - target_ph).abs() > 4
        {
            win.window()
                .set_size(slint::LogicalSize::new(fit_lw, fit_lh));
        }
    } else {
        win.window()
            .set_size(slint::LogicalSize::new(fit_lw, fit_lh));
    }
    st.saved_win_size = (fit_lw, fit_lh);
    let win_w = target_pw.min(ww);
    let win_h = target_ph.min(wh);
    if st.is_top_docked {
        let mut nx = st.dock_normal_x;
        if (nx == 0 && st.db.get_setting("dock_normal_x", "").is_empty())
            || nx + win_w < wx + 100
            || nx > wx + ww - 100
        {
            nx = wx + ((ww - win_w) / 2).max(0);
            st.dock_normal_x = nx;
        }
        apply_top_dock_window_flags(win, hwnd, true);
        let ty = if is_autostart { wy - win_h + 4 } else { wy };
        move_window_pos(hwnd, nx, ty);
        win.window()
            .set_position(slint::PhysicalPosition::new(nx, ty));
    } else {
        let cx = (wx + (ww - win_w) / 2).max(wx);
        let cy = (wy + (wh - win_h) / 2).max(wy);
        move_window_pos(hwnd, cx, cy);
        win.window()
            .set_position(slint::PhysicalPosition::new(cx, cy));
    }
}

fn show_and_activate(win: &MainWindow, state: &mut AppState) {
    state.is_hidden_to_tray = false;
    state.startup_revealed = true;
    state.dock_suppress_until = None;
    let _ = win.show();
    refresh_theme(win, state);
    if let Some(hwnd) = get_hwnd(win) {
        apply_window_visual_effects(hwnd);
        activate_window_hwnd(hwnd);
        if state.is_top_docked {
            state.dock_auto_hide_grace_until = Some(Instant::now() + Duration::from_millis(2500));
            dock_show_slide_down(win, state);
        } else {
            trigger_async_desktop_scan(state, false, false);
        }
    }
}

fn main() {
    // 一键更新重启：新进程先等旧进程退出并清理 .old，再接管单实例互斥量
    updater::wait_old_process_and_cleanup(updater::parse_wait_pid_from_args());
    let (tx, rx) = mpsc::channel::<AppEvent>();
    let Some(_instance_guard) = acquire_single_instance(tx.clone()) else {
        // 已有实例运行并已唤醒，当前进程退出
        return;
    };

    let db = Database::open_default().expect("无法初始化 DesktopHub 数据库");
    sync_autostart_if_needed();
    let is_autostart = std::env::args().any(|a| a == "--autostart");
    let is_top_docked = db.get_setting("is_top_docked", "0") == "1";
    let auto_clean_duplicates = db.get_setting("auto_clean_duplicates", "1") == "1";
    let hotkey_enabled = db.get_setting("hotkey_enabled", "1") == "1";
    let hotkey_preset = db.get_setting("hotkey_preset", "alt_q");
    let saved_dock_x: i32 = db
        .get_setting("dock_normal_x", "0")
        .parse()
        .unwrap_or(0);
    let saved_w: f32 = db
        .get_setting("window_width", "1120")
        .parse::<f32>()
        .unwrap_or(DEFAULT_WIN_W)
        .clamp(MIN_WIN_W, MAX_WIN_W);
    let saved_h: f32 = db
        .get_setting("window_height", "700")
        .parse::<f32>()
        .unwrap_or(DEFAULT_WIN_H)
        .clamp(MIN_WIN_H, MAX_WIN_H);

    set_tray_top_docked(is_top_docked);
    update_global_hotkey(hotkey_enabled, &hotkey_preset);

    let win = MainWindow::new().expect("无法创建 Slint 主窗口");
    win.set_cur_hotkey_enabled(hotkey_enabled);
    win.set_cur_hotkey_preset(SharedString::from(hotkey_preset.as_str()));
    win.set_cur_auto_clean(auto_clean_duplicates);
    win.set_app_version(SharedString::from(env!("CARGO_PKG_VERSION")));
    win.set_update_status(SharedString::from("点击检查更新（GitHub Releases）"));

    // 填充静态预设列表
    let icon_models: Vec<IconPresetModel> = PRESET_ICONS
        .iter()
        .map(|e| IconPresetModel {
            key: SharedString::from(e.key),
            label: SharedString::from(e.label),
            svg_path: SharedString::from(e.svg_path),
        })
        .collect();
    win.set_preset_icons(ModelRc::new(VecModel::from(icon_models)));

    let theme_models: Vec<ThemePresetModel> = THEME_PRESETS
        .iter()
        .map(|t| ThemePresetModel {
            key: SharedString::from(t.key),
            name: SharedString::from(t.name),
            primary: rgb(t.primary),
            accent: rgb(t.accent),
        })
        .collect();
    win.set_theme_presets(ModelRc::new(VecModel::from(theme_models)));

    let bg_models: Vec<BgPresetModel> = BG_GRADIENT_PRESETS
        .iter()
        .map(|b| BgPresetModel {
            key: SharedString::from(b.key),
            name: SharedString::from(b.name),
            c0: rgb(b.c0),
            c1: rgb(b.c1),
        })
        .collect();
    win.set_bg_presets(ModelRc::new(VecModel::from(bg_models)));

    let anim_timer = Rc::new(Timer::default());
    let tip_clear_timer = Rc::new(Timer::default());
    let (async_scan_tx, async_scan_rx) = mpsc::channel::<AsyncInboxPayload>();
    let async_scan_timer = Rc::new(Timer::default());
    let inbox_scan_in_flight = Rc::new(Cell::new(false));
    let state = Rc::new(RefCell::new(AppState {
        db,
        icons: IconCache::new(),
        categories: Vec::new(),
        current_category_id: None,
        cards: Vec::new(),
        all_desktop_items: Vec::new(),
        filtered_inbox_indices: Vec::new(),
        checked_paths: HashSet::new(),
        search_keyword: String::new(),
        drawer_filter: String::new(),
        new_cat_icon: "📁".to_string(),
        pending_trash_target: None,
        broken_items: Vec::new(),
        pending_dropped_paths: Vec::new(),
        auto_clean_duplicates,
        saved_win_size: (saved_w, saved_h),
        is_drawer_visible: true,
        is_top_docked,
        dock_normal_x: saved_dock_x,
        drag_offset: None,
        dock_anim: None,
        dock_leave_deadline: None,
        dock_suppress_until: None,
        dock_auto_hide_grace_until: None,
        is_hidden_to_tray: false,
        startup_revealed: false,
        user_toggled_drawer: false,
        cached_wallpaper: RefCell::new(None),
        anim_timer: Rc::clone(&anim_timer),
        tip_clear_timer,
        desktop_dirs_sig: Vec::new(),
        last_sig_check: None,
        last_card_icon_check: None,
        inbox_scan_in_flight: Rc::clone(&inbox_scan_in_flight),
        pending_force_scan: false,
        pending_manual_tip: false,
        async_scan_tx,
        async_scan_timer: Rc::clone(&async_scan_timer),
        updater: Arc::new(updater::UpdaterState::new()),
        update_info: None,
        update_busy: false,
    }));

    let (init_cards, init_shortcuts, init_bg_mode, init_bg_path) = {
        let mut st = state.borrow_mut();
        refresh_theme_inner(&win, &st, false);
        reload_categories(&win, &mut st);
        let total_archived = st.db.count_items(1).unwrap_or(0) as i32;
        win.set_archived_total(total_archived);
        st.is_drawer_visible = false;
        win.set_show_drawer(false);
        win.set_is_top_docked(st.is_top_docked);
        win.set_new_cat_icon_key(SharedString::from("📁"));
        win.set_new_cat_icon_path(SharedString::from(icon_svg_path("📁")));

        (
            st.db.get_items_by_category(None, 1).unwrap_or_default(),
            st.db.get_active_shortcuts().unwrap_or_default(),
            st.db.get_setting("bg_mode", "default"),
            st.db.get_setting("bg_image_path", ""),
        )
    };

    // 拉起后台预热线程（壁纸、桌面扫描、去重图标与本地磁盘缓存并行加载）
    let (warmup_tx, warmup_rx) = mpsc::channel::<WarmupPayload>();
    std::thread::spawn(move || {
        let keep_wp = init_bg_mode == "custom"
            && !init_bg_path.is_empty()
            && Path::new(&init_bg_path).exists();
        let wallpaper = if keep_wp {
            load_scaled_wallpaper_raw(&init_bg_path, 1600, 1000).map(|raw| (init_bg_path, raw))
        } else {
            None
        };

        let (desktop_items, clean_report) =
            scan_and_clean_desktop_items(&init_shortcuts, auto_clean_duplicates);
        let sig = get_desktop_dirs_signature();

        let mut seen = HashSet::new();
        let mut icons = Vec::new();

        for rec in &init_cards {
            let is_dir = rec.item_type == "folder";
            let (key, target, use_attrs) =
                resolve_icon_key_and_target(&rec.target_exec_path, &rec.current_storage_path, is_dir);
            if seen.insert(key.clone()) {
                if let Some((fp, raw)) =
                    load_or_extract_icon_raw_with_fp(&key, &target, use_attrs, is_dir)
                {
                    icons.push((key, fp, raw));
                }
            }
        }
        for item in &desktop_items {
            let is_dir = item.item_type == "folder";
            let (key, target, use_attrs) =
                resolve_icon_key_and_target(&item.target_exec, &item.path, is_dir);
            if seen.insert(key.clone()) {
                if let Some((fp, raw)) =
                    load_or_extract_icon_raw_with_fp(&key, &target, use_attrs, is_dir)
                {
                    icons.push((key, fp, raw));
                }
            }
        }

        let broken_items = detect_broken_items(&init_cards);

        let _ = warmup_tx.send(WarmupPayload {
            wallpaper,
            icons,
            desktop_items,
            clean_report,
            sig,
            broken_items,
        });
        let _ = prune_icon_cache(&seen, keep_wp);
    });

    // 预先计算目标位置与记忆宽高并写入 Slint 窗口属性，避免 event loop 建窗时先在 OS 默认坐标 (104,104) 闪现
    let init_show = !is_autostart || is_top_docked;
    {
        let (wx0, wy0, ww0, wh0) = get_work_area(None);
        let wsf = win.window().scale_factor();
        let sf = if wsf > 1.01 {
            wsf
        } else {
            get_system_scale_factor().max(wsf)
        };
        let (init_lw, init_lh) = fit_window_logical_size(saved_w, saved_h, ww0, wh0, sf);
        let approx_w = (init_lw * sf).round() as i32;
        let approx_h = (init_lh * sf).round() as i32;
        let (init_x, init_y) = {
            let mut st = state.borrow_mut();
            st.saved_win_size = (init_lw, init_lh);
            st.is_hidden_to_tray = !init_show;
            st.startup_revealed = !init_show;
            if st.is_top_docked {
                let mut nx = st.dock_normal_x;
                if (nx == 0 && st.db.get_setting("dock_normal_x", "").is_empty())
                    || nx + approx_w < wx0 + 100
                    || nx > wx0 + ww0 - 100
                {
                    nx = wx0 + ((ww0 - approx_w) / 2).max(0);
                    st.dock_normal_x = nx;
                }
                if is_autostart {
                    (nx, wy0 - approx_h + 4)
                } else {
                    (nx, wy0)
                }
            } else {
                (
                    (wx0 + (ww0 - approx_w) / 2).max(wx0),
                    (wy0 + (wh0 - approx_h) / 2).max(wy0),
                )
            }
        };
        win.window()
            .set_size(slint::LogicalSize::new(init_lw, init_lh));
        win.window()
            .set_position(slint::PhysicalPosition::new(init_x, init_y));
    }

    // 监听 winit 原生窗口事件：无边框拖拽缩放尺寸持久化 & 外部文件直接拖入收纳
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        let resize_save_timer = Rc::new(Timer::default());
        let pending_size = Rc::new(Cell::new(None::<(f32, f32)>));
        let drop_batch_timer = Rc::new(Timer::default());
        let drop_queue: Rc<RefCell<Vec<PathBuf>>> = Rc::new(RefCell::new(Vec::new()));

        let ww_ev = ww.clone();
        let st_ev = Rc::clone(&st_ref);
        let resize_timer_cb = Rc::clone(&resize_save_timer);
        let pending_size_cb = Rc::clone(&pending_size);
        let drop_timer_cb = Rc::clone(&drop_batch_timer);
        let drop_queue_cb = Rc::clone(&drop_queue);

        win.window().on_winit_window_event(move |win_ref, event| {
            match event {
                WindowEvent::HoveredFile(_) => {
                    if let Some(w) = ww_ev.upgrade() {
                        w.set_is_file_drop_hover(true);
                    }
                }
                WindowEvent::HoveredFileCancelled => {
                    if let Some(w) = ww_ev.upgrade() {
                        w.set_is_file_drop_hover(false);
                    }
                }
                WindowEvent::DroppedFile(path) => {
                    if let Some(w) = ww_ev.upgrade() {
                        w.set_is_file_drop_hover(false);
                    }
                    drop_queue_cb.borrow_mut().push(path.clone());
                    let ww_d = ww_ev.clone();
                    let st_d = Rc::clone(&st_ev);
                    let q_d = Rc::clone(&drop_queue_cb);
                    drop_timer_cb.start(TimerMode::SingleShot, Duration::from_millis(50), move || {
                        let raw_paths = std::mem::take(&mut *q_d.borrow_mut());
                        let mut valid = Vec::new();
                        let mut seen = HashSet::new();
                        for p in raw_paths {
                            let key = p.to_string_lossy().to_lowercase();
                            if seen.insert(key) {
                                valid.push(p);
                            }
                        }
                        if valid.is_empty() {
                            return;
                        }
                        let Some(w) = ww_d.upgrade() else { return };
                        let Ok(mut st) = st_d.try_borrow_mut() else { return };
                        if let Some(cid) = st.current_category_id {
                            archive_dropped_paths(&w, &mut st, &valid, cid);
                        } else {
                            let valid_filtered: Vec<PathBuf> = valid
                                .into_iter()
                                .filter(|p| p.exists() && !is_self_or_storage_path(p))
                                .collect();
                            if valid_filtered.is_empty() {
                                set_status_tip_timed(
                                    &w,
                                    &st,
                                    "拖入失败：文件不存在或属于软件自身存储目录",
                                );
                                return;
                            }
                            let cnt = valid_filtered.len() as i32;
                            st.pending_dropped_paths = valid_filtered;
                            w.set_pending_drop_count(cnt);
                            w.set_menu_x((st.saved_win_size.0 - 210.0).max(40.0) / 2.0);
                            w.set_menu_y((st.saved_win_size.1 - 240.0).max(60.0) / 2.0);
                            w.set_menu_mode(SharedString::from("drop-archive"));
                        }
                    });
                }
                WindowEvent::Resized(phys_size) => {
                    if phys_size.width > 0 && phys_size.height > 0 {
                        let sf = win_ref.scale_factor();
                        let lw = (phys_size.width as f32 / sf).round();
                        let lh = (phys_size.height as f32 / sf).round();
                        if lw >= 640.0 && lh >= 480.0 {
                            pending_size_cb.set(Some((lw, lh)));
                            let ww_r = ww_ev.clone();
                            let st_r = Rc::clone(&st_ev);
                            let ps_r = Rc::clone(&pending_size_cb);
                            resize_timer_cb.start(
                                TimerMode::SingleShot,
                                Duration::from_millis(400),
                                move || {
                                    let Some((nw, nh)) = ps_r.take() else { return };
                                    let Some(w) = ww_r.upgrade() else { return };
                                    let Ok(mut st) = st_r.try_borrow_mut() else { return };
                                    if (st.saved_win_size.0 - nw).abs() > 1.0
                                        || (st.saved_win_size.1 - nh).abs() > 1.0
                                    {
                                        st.saved_win_size = (nw, nh);
                                        st.db.set_setting("window_width", &format!("{:.0}", nw));
                                        st.db.set_setting("window_height", &format!("{:.0}", nh));
                                    }
                                    if st.is_top_docked && st.dock_anim.is_none() {
                                        if let Some(hwnd) = get_hwnd(&w) {
                                            let (sx, _, sw, _) = get_work_area(Some(hwnd));
                                            if let Some((wx, wy, ww_px, _)) = get_window_rect(hwnd) {
                                                let clamped_x = wx.clamp(sx, (sx + sw - ww_px).max(sx));
                                                st.dock_normal_x = clamped_x;
                                                st.db.set_setting("dock_normal_x", &clamped_x.to_string());
                                                if clamped_x != wx {
                                                    move_window_pos(hwnd, clamped_x, wy);
                                                }
                                            }
                                        }
                                    }
                                },
                            );
                        }
                    }
                }
                _ => {}
            }
            EventResult::Propagate
        });
    }

    // 预热结果与无闪烁首帧展示定时器：先在窗口隐藏状态下完成 HWND 样式/位置配置与缓存内容注入，再显式出窗
    let warmup_poll_timer = Rc::new(Timer::default());
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        let wp_timer_cb = Rc::clone(&warmup_poll_timer);
        let hwnd_configured = std::cell::Cell::new(false);
        let warmup_applied = std::cell::Cell::new(false);
        let revealed = std::cell::Cell::new(!init_show);
        let startup_started = Instant::now();
        warmup_poll_timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            let Some(w) = ww.upgrade() else { return };

            if !hwnd_configured.get() && get_hwnd(&w).is_some() {
                hwnd_configured.set(true);
                let mut st = st_ref.borrow_mut();
                configure_startup_hwnd(&w, &mut st, is_autostart);
            }

            if !warmup_applied.get() {
                if let Ok(payload) = warmup_rx.try_recv() {
                    warmup_applied.set(true);
                    let mut st = st_ref.borrow_mut();

                    if let Some((wp_path, raw)) = payload.wallpaper {
                        let img = raw.into_slint_image();
                        *st.cached_wallpaper.borrow_mut() = Some((wp_path.clone(), img.clone()));
                        if st.db.get_setting("bg_mode", "default") == "custom"
                            && st.db.get_setting("bg_image_path", "") == wp_path
                        {
                            w.set_bg_wallpaper(img);
                            w.set_has_wallpaper(true);
                        }
                    }

                    for (k, fp, raw) in payload.icons {
                        st.icons.insert_raw_with_fp(k, fp, raw);
                    }

                    st.desktop_dirs_sig = payload.sig;
                    st.last_sig_check = Some(Instant::now());
                    st.last_card_icon_check = Some(Instant::now());
                    apply_broken_items(&w, &mut st, payload.broken_items);
                    apply_inbox_items(&w, &mut st, payload.desktop_items, payload.clean_report);
                    if !st.user_toggled_drawer {
                        st.is_drawer_visible = !st.all_desktop_items.is_empty();
                        w.set_show_drawer(st.is_drawer_visible);
                    }
                    reload_cards(&w, &mut st);
                }
            }

            if !revealed.get()
                && hwnd_configured.get()
                && (warmup_applied.get() || startup_started.elapsed() >= Duration::from_millis(450))
            {
                revealed.set(true);
                let mut st = st_ref.borrow_mut();
                if !st.is_hidden_to_tray {
                    configure_startup_hwnd(&w, &mut st, is_autostart);
                    if st.is_top_docked && !is_autostart {
                        st.dock_auto_hide_grace_until =
                            Some(Instant::now() + Duration::from_millis(2500));
                    }
                    st.startup_revealed = true;
                    let _ = w.show();
                    if let Some(hwnd) = get_hwnd(&w) {
                        if st.is_top_docked {
                            apply_top_dock_window_flags(&w, hwnd, true);
                        }
                        if !is_autostart {
                            activate_window_hwnd(hwnd);
                        }
                    }
                }
            }

            if warmup_applied.get() && revealed.get() {
                wp_timer_cb.stop();
            }
        });
    }

    // 首次启动创建桌面快捷方式
    {
        let st = state.borrow();
        if ensure_desktop_shortcut_on_first_launch(&st.db) {
            set_status_tip_timed(
                &win,
                &st,
                "已为您在桌面生成快捷方式！可双击启动或随时拖入任务栏固定。",
            );
        }
    }

    // 唤醒后台桌面扫描按需消费定时器（空转时停止，仅在扫描进行中启用）
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        let scan_timer_cb = Rc::clone(&async_scan_timer);
        let in_flight = Rc::clone(&inbox_scan_in_flight);
        async_scan_timer.start(TimerMode::Repeated, Duration::from_millis(20), move || {
            let Ok(payload) = async_scan_rx.try_recv() else {
                return;
            };
            in_flight.set(false);
            scan_timer_cb.stop();
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            for (k, fp, raw) in payload.desktop_icons {
                st.icons.insert_raw_with_fp(k, fp, raw);
            }
            let mut updated_card_icons = 0usize;
            let mut any_card_icon_changed = false;
            for (k, fp, raw) in payload.card_icons {
                match st.icons.insert_raw_with_fp(k, fp, raw) {
                    IconInsertOutcome::Updated => {
                        updated_card_icons += 1;
                        any_card_icon_changed = true;
                    }
                    IconInsertOutcome::Inserted => {
                        any_card_icon_changed = true;
                    }
                    IconInsertOutcome::Unchanged => {}
                }
            }
            if let Some((desktop_items, clean_report, sig)) = payload.desktop_result {
                let had_clean_msg =
                    !clean_report.cleaned.is_empty() || !clean_report.failed.is_empty();
                st.desktop_dirs_sig = sig;
                apply_inbox_items(&w, &mut st, desktop_items, clean_report);
                if payload.notify_manual && !had_clean_msg {
                    let cnt = st.all_desktop_items.len();
                    let msg = if updated_card_icons > 0 {
                        format!("桌面扫描完成，当前 {cnt} 项待整理，已刷新 {updated_card_icons} 个变更图标")
                    } else {
                        format!("桌面扫描完成，当前 {cnt} 项待整理")
                    };
                    set_status_tip_timed(&w, &st, msg);
                }
                if !st.user_toggled_drawer {
                    st.is_drawer_visible = !st.all_desktop_items.is_empty();
                    w.set_show_drawer(st.is_drawer_visible);
                }
            }
            if any_card_icon_changed {
                reload_cards(&w, &mut st);
            }
            if st.pending_force_scan {
                st.pending_force_scan = false;
                let notify = st.pending_manual_tip;
                st.pending_manual_tip = false;
                trigger_async_desktop_scan(&mut st, true, notify);
            }
        });
        async_scan_timer.stop();
    }

    // 启动系统托盘线程 & 主线程事件轮询定时器（零跨线程 Rc 限制）
    spawn_tray_thread(tx);
    let tray_poll_timer = Timer::default();
    {
        let ww = win.as_weak();
        let st_ev = Rc::clone(&state);
        tray_poll_timer.start(TimerMode::Repeated, Duration::from_millis(50), move || {
            while let Ok(ev) = rx.try_recv() {
                let Some(w) = ww.upgrade() else { return };
                match ev {
                    AppEvent::Activate | AppEvent::TrayShow => {
                        let mut st = st_ev.borrow_mut();
                        show_and_activate(&w, &mut st);
                    }
                    AppEvent::HotkeyToggle => {
                        let mut st = st_ev.borrow_mut();
                        if st.is_hidden_to_tray {
                            show_and_activate(&w, &mut st);
                        } else if st.is_top_docked {
                            let is_slid_hidden = get_hwnd(&w)
                                .and_then(|hwnd| {
                                    let (_, st_y, _, _) = get_work_area(Some(hwnd));
                                    get_window_rect(hwnd).map(|(_, wy, _, _)| wy < st_y)
                                })
                                .unwrap_or(true);
                            if is_slid_hidden {
                                show_and_activate(&w, &mut st);
                            } else {
                                dock_force_hide_slide_up(&w, &mut st);
                            }
                        } else {
                            let minimized = get_hwnd(&w).is_some_and(is_window_minimized);
                            if minimized {
                                show_and_activate(&w, &mut st);
                            } else {
                                let _ = w.hide();
                                st.is_hidden_to_tray = true;
                            }
                        }
                    }
                    AppEvent::HotkeyConflict(label) => {
                        let st = st_ev.borrow();
                        set_status_tip_timed(
                            &w,
                            &st,
                            format!("全局快捷键 {label} 已被其他程序占用，请在设置中更换"),
                        );
                    }
                    AppEvent::TrayToggle => {
                        let mut st = st_ev.borrow_mut();
                        if st.is_hidden_to_tray {
                            show_and_activate(&w, &mut st);
                        } else {
                            let _ = w.hide();
                            st.is_hidden_to_tray = true;
                        }
                    }
                    AppEvent::TrayToggleTopDock => {
                        let mut st = st_ev.borrow_mut();
                        let next = !st.is_top_docked;
                        st.is_top_docked = next;
                        st.db.set_setting("is_top_docked", if next { "1" } else { "0" });
                        st.dock_leave_deadline = None;
                        st.dock_anim = None;
                        w.set_is_top_docked(next);
                        if st.is_hidden_to_tray {
                            let _ = w.show();
                            st.is_hidden_to_tray = false;
                            st.startup_revealed = true;
                        }
                        if let Some(hwnd) = get_hwnd(&w) {
                            apply_top_dock_window_flags(&w, hwnd, next);
                            activate_window_hwnd(hwnd);
                            let (wx, wy, ww, wh) = get_work_area(Some(hwnd));
                            let wsf = w.window().scale_factor();
                            let sf = if wsf.is_finite() && wsf > 0.5 {
                                wsf
                            } else {
                                get_system_scale_factor()
                            };
                            let fallback_w = (st.saved_win_size.0 * sf).round() as i32;
                            let fallback_h = (st.saved_win_size.1 * sf).round() as i32;
                            let (_, _, win_w, win_h) =
                                get_window_rect(hwnd).unwrap_or((0, 0, fallback_w, fallback_h));
                            if next {
                                let mut nx = st.dock_normal_x;
                                if nx + win_w < wx + 100 || nx > wx + ww - 100 {
                                    nx = wx + ((ww - win_w) / 2).max(0);
                                    st.dock_normal_x = nx;
                                }
                                st.db.set_setting("dock_normal_x", &nx.to_string());
                                move_window_pos(hwnd, nx, wy);
                                st.dock_auto_hide_grace_until =
                                    Some(Instant::now() + Duration::from_millis(2500));
                                set_status_tip_timed(&w, &st, "已开启顶部吸顶自动隐藏");
                            } else {
                                move_window_pos(
                                    hwnd,
                                    (wx + (ww - win_w) / 2).max(wx),
                                    (wy + (wh - win_h) / 2).max(wy),
                                );
                                set_status_tip_timed(&w, &st, "已切换为桌面居中显示");
                            }
                        } else {
                            set_tray_top_docked(next);
                        }
                    }
                    AppEvent::TrayToggleAutostart => {
                        let cur = get_autostart_state();
                        let ok = set_autostart_state(!cur);
                        w.set_cur_autostart(get_autostart_state());
                        if !ok {
                            let st = st_ev.borrow();
                            set_status_tip_timed(
                                &w,
                                &st,
                                "开机自启设置失败，请检查系统权限或安全软件拦截",
                            );
                        }
                    }
                    AppEvent::TrayOpenSettings => {
                        let mut st = st_ev.borrow_mut();
                        show_and_activate(&w, &mut st);
                        refresh_theme(&w, &st);
                        w.set_show_settings_modal(true);
                    }
                    AppEvent::TrayCheckUpdate => {
                        {
                            let mut st = st_ev.borrow_mut();
                            show_and_activate(&w, &mut st);
                            refresh_theme(&w, &st);
                            w.set_show_settings_modal(true);
                        }
                        w.invoke_check_update();
                    }
                    AppEvent::TrayOpenStorage => {
                        let dir = get_storage_base_dir();
                        shell_open_async(dir.to_string_lossy().into_owned());
                    }
                    AppEvent::TrayQuit => {
                        remove_tray_icon();
                        let _ = slint::quit_event_loop();
                    }
                }
            }
        });
    }

    // --- 窗口拖拽 & 吸顶动画定时器 ---
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_window_drag_start(move |_, _| {
            let Some(w) = ww.upgrade() else { return };
            let Some(hwnd) = get_hwnd(&w) else { return };
            let Some((wx, wy, _, _)) = get_window_rect(hwnd) else { return };
            let (cx, cy) = get_cursor_pos();
            let mut st = st_ref.borrow_mut();
            st.dock_anim = None;
            st.drag_offset = Some((cx - wx, cy - wy));
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_window_drag_move(move |_, _| {
            let Some(w) = ww.upgrade() else { return };
            let Some(hwnd) = get_hwnd(&w) else { return };
            let (cx, cy) = get_cursor_pos();
            let mut st = st_ref.borrow_mut();
            let Some((ox, oy)) = st.drag_offset else { return };
            let nx = cx - ox;
            let ny = cy - oy;
            let (_, screen_top, _, _) = get_work_area(Some(hwnd));
            if st.is_top_docked && ny > screen_top + 30 {
                st.is_top_docked = false;
                st.db.set_setting("is_top_docked", "0");
                st.dock_leave_deadline = None;
                apply_top_dock_window_flags(&w, hwnd, false);
                w.set_is_top_docked(false);
                set_status_tip_timed(&w, &st, "已拖出屏幕边缘，退出吸顶");
            }
            move_window_pos(hwnd, nx, ny);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_window_drag_end(move || {
            let Some(w) = ww.upgrade() else { return };
            let Some(hwnd) = get_hwnd(&w) else { return };
            let mut st = st_ref.borrow_mut();
            if st.drag_offset.take().is_none() {
                return;
            }
            let Some((wx, wy, _, _)) = get_window_rect(hwnd) else { return };
            let (_, screen_top, _, _) = get_work_area(Some(hwnd));
            if wy <= screen_top + 25 {
                st.is_top_docked = true;
                st.dock_normal_x = wx;
                st.db.set_setting("is_top_docked", "1");
                st.db.set_setting("dock_normal_x", &wx.to_string());
                apply_top_dock_window_flags(&w, hwnd, true);
                w.set_is_top_docked(true);
                set_status_tip_timed(&w, &st, "已自动吸顶隐藏，鼠标滑至顶部即可唤出");
                st.dock_leave_deadline = Some(Instant::now() + Duration::from_millis(400));
            } else if st.is_top_docked {
                st.is_top_docked = false;
                st.db.set_setting("is_top_docked", "0");
                st.dock_leave_deadline = None;
                apply_top_dock_window_flags(&w, hwnd, false);
                w.set_is_top_docked(false);
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_window_enter(move || {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            if st.is_top_docked {
                if st
                    .dock_suppress_until
                    .is_some_and(|t| Instant::now() < t)
                {
                    return;
                }
                dock_show_slide_down(&w, &mut st);
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_window_leave(move || {
            let Some(_w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            if st.is_top_docked {
                st.dock_leave_deadline = Some(Instant::now() + Duration::from_millis(400));
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_hide_to_tray(move || {
            let Some(w) = ww.upgrade() else { return };
            let _ = w.hide();
            st_ref.borrow_mut().is_hidden_to_tray = true;
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_escape_window(move || {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            if st.is_top_docked {
                dock_force_hide_slide_up(&w, &mut st);
            } else {
                let _ = w.hide();
                st.is_hidden_to_tray = true;
            }
        });
    }

    // 16ms 动画步进定时器（按需启停）+ 150ms 边缘冲顶探测定时器
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        let timer_cb = Rc::clone(&anim_timer);
        anim_timer.start(TimerMode::Repeated, Duration::from_millis(16), move || {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            if let Some(ref anim) = st.dock_anim {
                let elapsed = anim.start_time.elapsed().as_millis() as f64;
                let t = (elapsed / anim.duration_ms as f64).min(1.0);
                let ease = 1.0 - (1.0 - t).powi(3); // OutCubic
                let cur_y =
                    anim.start_y + ((anim.target_y - anim.start_y) as f64 * ease).round() as i32;
                if let Some(hwnd) = get_hwnd(&w) {
                    if let Some((wx, _, _, _)) = get_window_rect(hwnd) {
                        move_window_pos(hwnd, wx, cur_y);
                    }
                }
                if t >= 1.0 {
                    st.dock_anim = None;
                }
            }
            let has_anim = st.dock_anim.is_some();
            drop(st);
            let need_scroll = (w.get_is_dragging_card() && w.get_drag_auto_scroll_dir() != 0)
                || (w.get_is_dragging_cat() && w.get_drag_cat_auto_scroll_dir() != 0);
            if need_scroll {
                w.invoke_tick_drag_autoscroll();
            }
            if !has_anim && !need_scroll {
                timer_cb.stop();
            }
        });
        anim_timer.stop();
    }
    {
        let st_ref = Rc::clone(&state);
        win.on_ensure_anim_timer(move || {
            let st = st_ref.borrow();
            if !st.anim_timer.running() {
                st.anim_timer.restart();
            }
        });
    }

    let edge_timer = Timer::default();
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        edge_timer.start(TimerMode::Repeated, Duration::from_millis(150), move || {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            if !st.is_top_docked || st.is_hidden_to_tray || !st.startup_revealed {
                return;
            }
            if let Some(deadline) = st.dock_leave_deadline {
                if Instant::now() >= deadline {
                    st.dock_leave_deadline = None;
                    dock_hide_slide_up(&w, &mut st);
                }
            }
            let Some(hwnd) = get_hwnd(&w) else { return };
            if !has_tool_window_style(hwnd) {
                apply_top_dock_window_flags(&w, hwnd, true);
            }
            let (screen_left, screen_top, screen_w, _) = get_work_area(Some(hwnd));
            let screen_right = screen_left + screen_w;
            let Some((wx, wy, ww_px, wh_px)) = get_window_rect(hwnd) else { return };
            if is_window_minimized(hwnd) || wy <= -20000 {
                let _ = w.show();
                activate_window_hwnd(hwnd);
                apply_top_dock_window_flags(&w, hwnd, true);
                move_window_pos(hwnd, st.dock_normal_x, screen_top - wh_px + 4);
                return;
            }

            let mut nx = st.dock_normal_x;
            if nx + ww_px < screen_left + 100 || nx > screen_right - 100 {
                nx = screen_left + ((screen_w - ww_px) / 2).max(0);
                st.dock_normal_x = nx;
            }

            let (cx, cy) = get_cursor_pos();
            let in_window = cx >= wx && cx <= wx + ww_px && cy >= wy && cy <= wy + wh_px;
            if in_window {
                st.dock_auto_hide_grace_until = None;
            }
            if wy < screen_top {
                if cy >= screen_top && cy <= screen_top + 6 && cx >= nx && cx <= nx + ww_px {
                    if st
                        .dock_suppress_until
                        .is_some_and(|t| Instant::now() < t)
                    {
                        return;
                    }
                    dock_show_slide_down(&w, &mut st);
                    return;
                }
            } else if !in_window
                && st.dock_anim.is_none()
                && st.drag_offset.is_none()
                && st.dock_leave_deadline.is_none()
                && st
                    .dock_auto_hide_grace_until
                    .is_none_or(|t| Instant::now() >= t)
                && !w.get_show_settings_modal()
                && !w.get_show_icon_picker()
                && !w.get_show_rename_modal()
                && !w.get_show_broken_modal()
                && w.get_menu_mode().is_empty()
                && !w.get_is_dragging_card()
            {
                st.dock_leave_deadline = Some(Instant::now() + Duration::from_millis(250));
            }

            // 防 DWM/唤醒漂移自愈
            if st.dock_anim.is_none() && st.drag_offset.is_none() {
                let target_hidden_y = screen_top - wh_px + 4;
                let at_hidden = (wy - target_hidden_y).abs() <= 2;
                let at_shown = (wy - screen_top).abs() <= 2;
                if !at_hidden && !at_shown {
                    if in_window {
                        dock_show_slide_down(&w, &mut st);
                    } else {
                        move_window_pos(hwnd, nx, target_hidden_y);
                    }
                }
            }
        });
    }

    // --- 业务回调绑定 ---
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_search_changed(move |text| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            st.search_keyword = text.trim().to_string();
            reload_cards(&w, &mut st);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_search_enter(move || {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            if let Some(first) = st.cards.first().cloned() {
                handle_launch_card(&w, &mut st, first.id, false);
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_toggle_drawer(move || {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            st.user_toggled_drawer = true;
            st.is_drawer_visible = !st.is_drawer_visible;
            w.set_show_drawer(st.is_drawer_visible);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_open_storage(move || {
            let dir = get_storage_base_dir();
            shell_open_async(dir.to_string_lossy().into_owned());
            if let Some(w) = ww.upgrade() {
                let mut st = st_ref.borrow_mut();
                if st.is_top_docked {
                    dock_force_hide_slide_up(&w, &mut st);
                }
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_open_settings(move || {
            let Some(w) = ww.upgrade() else { return };
            let st = st_ref.borrow();
            refresh_theme(&w, &st);
            w.set_show_settings_modal(true);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_switch_category(move |cat_id| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            st.current_category_id = if cat_id < 0 { None } else { Some(cat_id as i64) };
            w.set_right_page(0);
            reload_categories(&w, &mut st);
            reload_cards(&w, &mut st);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_reorder_category(move |from_idx, to_idx| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            let f = from_idx as usize;
            let t = to_idx as usize;
            if f < st.categories.len() && t < st.categories.len() && f != t {
                let item = st.categories.remove(f);
                st.categories.insert(t, item);
                let ids: Vec<i64> = st.categories.iter().map(|c| c.id).collect();
                let _ = st.db.reorder_categories(&ids);
                reload_categories(&w, &mut st);
                set_status_tip_timed(&w, &st, "分类顺序已保存");
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_submit_create_category(move |name| {
            let Some(w) = ww.upgrade() else { return };
            let trimmed = name.trim();
            if trimmed.is_empty() {
                set_status_tip_timed(&w, &st_ref.borrow(), "请输入分类名称！");
                return;
            }
            let mut st = st_ref.borrow_mut();
            let icon = st.new_cat_icon.clone();
            match st.db.add_category(trimmed, &icon) {
                Ok(_) => {
                    w.set_show_create_popover(false);
                    w.set_new_cat_name(SharedString::from(""));
                    reload_categories(&w, &mut st);
                    set_status_tip_timed(&w, &st, format!("成功新建分类: {trimmed}"));
                }
                Err(e) => set_status_tip_timed(&w, &st, format!("创建失败: {e}")),
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_update_category_name(move |cat_id, new_name| {
            let Some(w) = ww.upgrade() else { return };
            let trimmed = new_name.trim();
            if trimmed.is_empty() {
                set_status_tip_timed(&w, &st_ref.borrow(), "分类名称不能为空！");
                return;
            }
            let mut st = st_ref.borrow_mut();
            if let Err(e) = st.db.update_category(cat_id as i64, trimmed, None) {
                set_status_tip_timed(&w, &st, format!("保存失败: {e}"));
            } else {
                reload_categories(&w, &mut st);
                reload_cards(&w, &mut st);
                set_status_tip_timed(&w, &st, format!("分类名称已更新为【{trimmed}】"));
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_swap_category(move |id1, id2| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            let _ = st.db.swap_category_order(id1 as i64, id2 as i64);
            reload_categories(&w, &mut st);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_delete_category(move |cat_id| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            if st.categories.len() <= 1 {
                set_status_tip_timed(&w, &st, "至少保留一个分类，无法全部删除！");
                return;
            }
            let cid = cat_id as i64;
            if let Ok(fb) = st.db.delete_category(cid) {
                if st.current_category_id == Some(cid) {
                    st.current_category_id = fb;
                }
                refresh_all(&w, &mut st);
                set_status_tip_timed(&w, &st, "分类已删除，所属收纳项已安全转移。");
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_select_icon(move |cat_id, icon_key| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            let k = icon_key.to_string();
            if cat_id < 0 {
                st.new_cat_icon = k.clone();
                w.set_new_cat_icon_key(icon_key);
                w.set_new_cat_icon_path(SharedString::from(icon_svg_path(&k)));
            } else {
                let _ = st.db.update_category_icon(cat_id as i64, &k);
                reload_categories(&w, &mut st);
                set_status_tip_timed(&w, &st, "分类图标已更新");
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_scan_desktop(move || {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            set_status_tip_timed(&w, &st, "正在后台扫描桌面...");
            trigger_async_desktop_scan(&mut st, true, true);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_drawer_filter_changed(move |text| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            st.drawer_filter = text.trim().to_string();
            render_inbox(&w, &mut st);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_toggle_inbox_check(move |visible_idx| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            if let Some(&real_idx) = st.filtered_inbox_indices.get(visible_idx as usize) {
                if let Some(item) = st.all_desktop_items.get(real_idx) {
                    let p = item.path.clone();
                    if !st.checked_paths.remove(&p) {
                        st.checked_paths.insert(p);
                    }
                    render_inbox(&w, &mut st);
                }
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_toggle_select_all(move || {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            let visible_paths: Vec<String> = st
                .filtered_inbox_indices
                .iter()
                .filter_map(|&idx| st.all_desktop_items.get(idx).map(|it| it.path.clone()))
                .collect();
            if visible_paths.is_empty() {
                return;
            }
            let all_selected = visible_paths.iter().all(|p| st.checked_paths.contains(p));
            if all_selected {
                for p in visible_paths {
                    st.checked_paths.remove(&p);
                }
            } else {
                for p in visible_paths {
                    st.checked_paths.insert(p);
                }
            }
            render_inbox(&w, &mut st);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_archive_single(move |visible_idx, cat_id| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            let Some(&real_idx) = st.filtered_inbox_indices.get(visible_idx as usize) else {
                return;
            };
            let Some(item) = st.all_desktop_items.get(real_idx).cloned() else {
                return;
            };
            let Some(cat) = st
                .categories
                .iter()
                .find(|c| c.id == cat_id as i64)
                .cloned()
            else {
                return;
            };
            match archive_item(&item, &cat, &st.db) {
                Ok(_) => {
                    st.all_desktop_items.retain(|it| it.path != item.path);
                    st.checked_paths.remove(&item.path);
                    render_inbox(&w, &mut st);
                    if !st.user_toggled_drawer {
                        st.is_drawer_visible = !st.all_desktop_items.is_empty();
                        w.set_show_drawer(st.is_drawer_visible);
                    }
                    refresh_cards_and_async_inbox(&w, &mut st);
                    set_status_tip_timed(
                        &w,
                        &st,
                        format!("已将【{}】收纳进【{}】，桌面图标已消失！", item.name, cat.name),
                    );
                }
                Err(e) => set_status_tip_timed(&w, &st, format!("归类失败: {e}")),
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_archive_batch(move |cat_id| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            let Some(cat) = st
                .categories
                .iter()
                .find(|c| c.id == cat_id as i64)
                .cloned()
            else {
                return;
            };
            let targets: Vec<DesktopItemInfo> = st
                .filtered_inbox_indices
                .iter()
                .filter_map(|&idx| st.all_desktop_items.get(idx))
                .filter(|it| st.checked_paths.contains(&it.path))
                .cloned()
                .collect();
            let mut moved_paths = HashSet::new();
            for item in targets {
                if archive_item(&item, &cat, &st.db).is_ok() {
                    moved_paths.insert(item.path);
                }
            }
            let ok_cnt = moved_paths.len();
            if !moved_paths.is_empty() {
                st.all_desktop_items.retain(|it| !moved_paths.contains(&it.path));
                for p in &moved_paths {
                    st.checked_paths.remove(p);
                }
                render_inbox(&w, &mut st);
                if !st.user_toggled_drawer {
                    st.is_drawer_visible = !st.all_desktop_items.is_empty();
                    w.set_show_drawer(st.is_drawer_visible);
                }
            }
            refresh_cards_and_async_inbox(&w, &mut st);
            set_status_tip_timed(&w, &st, format!("批量归类成功！{ok_cnt} 项已归入【{}】", cat.name));
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_launch_item(move |item_id| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            handle_launch_card(&w, &mut st, item_id as i64, false);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_launch_item_admin(move |item_id| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            handle_launch_card(&w, &mut st, item_id as i64, true);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_scan_broken_items(move || {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            let all = st.db.get_items_by_category(None, 1).unwrap_or_default();
            let broken = detect_broken_items(&all);
            let cnt = broken.len();
            apply_broken_items(&w, &mut st, broken);
            w.set_show_broken_modal(true);
            if cnt == 0 {
                set_status_tip_timed(&w, &st, "巡检完成：所有收纳卡片路径均有效");
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_clean_broken_items(move || {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            let list = std::mem::take(&mut st.broken_items);
            if list.is_empty() {
                w.set_show_broken_modal(false);
                return;
            }
            let ids: Vec<i64> = list.iter().map(|b| b.id).collect();
            for b in &list {
                let p = Path::new(&b.storage_path);
                if !b.storage_path.is_empty() && p.exists() {
                    let _ = send_to_trash(p);
                }
            }
            let removed = st.db.delete_items_batch(&ids).unwrap_or(0);
            w.set_show_broken_modal(false);
            apply_broken_items(&w, &mut st, Vec::new());
            refresh_cards_and_async_inbox(&w, &mut st);
            set_status_tip_timed(&w, &st, format!("已清理并移除 {removed} 项失效卡片"));
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_reorder_card(move |from_idx, to_idx| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            let f = from_idx as usize;
            let t = to_idx as usize;
            if f < st.cards.len() && t < st.cards.len() && f != t {
                let item = st.cards.remove(f);
                st.cards.insert(t, item);
                let ids: Vec<i64> = st.cards.iter().map(|c| c.id).collect();
                let _ = st.db.reorder_items(&ids);
                reload_cards(&w, &mut st);
                set_status_tip_timed(&w, &st, "图标顺序已保存");
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_restore_item(move |item_id| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            let Some(rec) = st.cards.iter().find(|r| r.id == item_id as i64).cloned() else {
                return;
            };
            match restore_item(&rec, &st.db) {
                Ok(_) => {
                    refresh_all(&w, &mut st);
                    set_status_tip_timed(&w, &st, format!("已将【{}】原路放回桌面！", rec.name));
                }
                Err(e) => set_status_tip_timed(&w, &st, format!("恢复失败: {e}")),
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_open_item_location(move |item_id| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            let Some(rec) = st.cards.iter().find(|r| r.id == item_id as i64).cloned() else {
                return;
            };
            let target = if !rec.current_storage_path.is_empty()
                && Path::new(&rec.current_storage_path).exists()
            {
                Some(rec.current_storage_path.clone())
            } else if !rec.target_exec_path.is_empty() && Path::new(&rec.target_exec_path).exists()
            {
                Some(rec.target_exec_path.clone())
            } else {
                None
            };

            if let Some(p) = target {
                open_in_explorer(&p);
                set_status_tip_timed(&w, &st, format!("已在文件夹中定位: {}", rec.name));
                if st.is_top_docked {
                    dock_force_hide_slide_up(&w, &mut st);
                }
            } else {
                set_status_tip_timed(&w, &st, "定位失败：目标文件已不存在");
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_copy_item_path(move |item_id| {
            let st = st_ref.borrow();
            if let Some(rec) = st.cards.iter().find(|r| r.id == item_id as i64) {
                if !rec.current_storage_path.is_empty() && copy_to_clipboard(&rec.current_storage_path)
                {
                    if let Some(w) = ww.upgrade() {
                        set_status_tip_timed(&w, &st, "路径已复制到剪贴板！");
                    }
                }
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_change_item_category(move |item_id, new_cat_id| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            let _ = st
                .db
                .update_item_category(item_id as i64, new_cat_id as i64);
            reload_categories(&w, &mut st);
            reload_cards(&w, &mut st);
            set_status_tip_timed(&w, &st, "已切换分类！");
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_request_trash_item(move |item_id| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            if let Some(rec) = st.cards.iter().find(|r| r.id == item_id as i64).cloned() {
                w.set_delete_toast_text(SharedString::from(format!(
                    "⚠️ 确定将【{}】移入系统回收站吗？可在系统回收站随时还原。",
                    rec.name
                )));
                st.pending_trash_target = Some(PendingTrashTarget::Card(rec));
                w.set_show_delete_toast(true);
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_request_trash_inbox(move |visible_idx| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            let Some(&real_idx) = st.filtered_inbox_indices.get(visible_idx as usize) else {
                return;
            };
            if let Some(item) = st.all_desktop_items.get(real_idx).cloned() {
                w.set_delete_toast_text(SharedString::from(format!(
                    "⚠️ 确定将桌面项目【{}】移入系统回收站吗？可在系统回收站随时还原。",
                    item.name
                )));
                st.pending_trash_target = Some(PendingTrashTarget::Inbox(item));
                w.set_show_delete_toast(true);
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_confirm_trash_item(move || {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            match st.pending_trash_target.take() {
                Some(PendingTrashTarget::Card(rec)) => {
                    let p = Path::new(&rec.current_storage_path);
                    if !p.exists() || send_to_trash(p) {
                        let _ = st.db.delete_item(rec.id);
                        set_status_tip_timed(&w, &st, format!("已移入回收站: {}", rec.name));
                    } else {
                        set_status_tip_timed(&w, &st, "移入回收站失败");
                    }
                    w.set_show_delete_toast(false);
                    refresh_all(&w, &mut st);
                }
                Some(PendingTrashTarget::Inbox(item)) => {
                    let p = Path::new(&item.path);
                    w.set_show_delete_toast(false);
                    if !p.exists() || send_to_trash(p) {
                        st.all_desktop_items.retain(|it| it.path != item.path);
                        st.checked_paths.remove(&item.path);
                        render_inbox(&w, &mut st);
                        if !st.user_toggled_drawer {
                            st.is_drawer_visible = !st.all_desktop_items.is_empty();
                            w.set_show_drawer(st.is_drawer_visible);
                        }
                        refresh_cards_and_async_inbox(&w, &mut st);
                        set_status_tip_timed(&w, &st, format!("已将桌面项目【{}】移入回收站", item.name));
                    } else {
                        set_status_tip_timed(
                            &w,
                            &st,
                            format!("移入回收站失败（文件可能被占用或缺少权限）: {}", item.name),
                        );
                    }
                }
                None => {
                    w.set_show_delete_toast(false);
                }
            }
        });
    }


    // --- 检查更新 / 一键下载重启（GitHub Releases） ---
    {
        let (update_tx, update_rx) = mpsc::channel::<UpdateEvent>();
        let update_timer = Rc::new(Timer::default());
        {
            let ww = win.as_weak();
            let st_ref = Rc::clone(&state);
            update_timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
                let Ok(event) = update_rx.try_recv() else { return };
                let Some(w) = ww.upgrade() else { return };
                match event {
                    UpdateEvent::Checked(result, manual) => {
                        let mut st = st_ref.borrow_mut();
                        st.update_busy = false;
                        w.set_update_busy(false);
                        match result {
                            Ok(info) => {
                                let has = info.has_update;
                                let msg = if has {
                                    let notes: String = info.notes.trim().chars().take(120).collect();
                                    if notes.is_empty() {
                                        format!("发现新版 v{}（当前 v{}），点击「下载并重启更新」", info.latest_version, info.current_version)
                                    } else {
                                        format!("发现新版 v{}（当前 v{}）：{notes}", info.latest_version, info.current_version)
                                    }
                                } else {
                                    format!("已是最新版 v{}", info.current_version)
                                };
                                w.set_update_available(has);
                                w.set_update_latest_version(if has {
                                    SharedString::from(&info.latest_version)
                                } else {
                                    SharedString::new()
                                });
                                w.set_update_status(SharedString::from(&msg));
                                if has || manual {
                                    set_status_tip_timed(&w, &st, msg);
                                }
                                st.update_info = Some(info);
                            }
                            Err(e) => {
                                let msg = format!("检查更新失败: {e}");
                                w.set_update_status(SharedString::from(&msg));
                                if manual {
                                    set_status_tip_timed(&w, &st, msg);
                                }
                            }
                        }
                    }
                    UpdateEvent::Progress(done, total) => {
                        let pct = if total > 0 {
                            ((done as f64 / total as f64) * 100.0).clamp(0.0, 100.0) as i32
                        } else {
                            0
                        };
                        w.set_update_status(SharedString::from(format!(
                            "正在下载更新… {pct}%（{:.1} / {:.1} MB）",
                            done as f64 / 1048576.0,
                            total as f64 / 1048576.0
                        )));
                    }
                    UpdateEvent::Downloaded(result) => {
                        let mut st = st_ref.borrow_mut();
                        st.update_busy = false;
                        w.set_update_busy(false);
                        match result {
                            Ok(session_id) => {
                                w.set_update_status(SharedString::from("下载校验通过，正在重启到新版本…"));
                                let updater = Arc::clone(&st.updater);
                                drop(st);
                                remove_tray_icon();
                                if let Err(e) = updater::apply_update_and_restart(&updater, &session_id) {
                                    let st = st_ref.borrow();
                                    let msg = format!("应用更新失败: {e}");
                                    w.set_update_status(SharedString::from(&msg));
                                    set_status_tip_timed(&w, &st, msg);
                                }
                            }
                            Err(e) => {
                                let msg = format!("下载更新失败: {e}");
                                w.set_update_status(SharedString::from(&msg));
                                set_status_tip_timed(&w, &st, msg);
                            }
                        }
                    }
                }
            });
        }
        // 启动静默检查一次（只提示，不自动下载）
        {
            let tx = update_tx.clone();
            std::thread::spawn(move || {
                let _ = tx.send(UpdateEvent::Checked(updater::check_for_updates(), false));
            });
        }
        {
            let ww = win.as_weak();
            let st_ref = Rc::clone(&state);
            let tx = update_tx.clone();
            win.on_check_update(move || {
                let Some(w) = ww.upgrade() else { return };
                {
                    let mut st = st_ref.borrow_mut();
                    if st.update_busy {
                        return;
                    }
                    st.update_busy = true;
                }
                w.set_update_busy(true);
                w.set_update_status(SharedString::from("正在检查更新…"));
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let _ = tx.send(UpdateEvent::Checked(updater::check_for_updates(), true));
                });
            });
        }
        {
            let ww = win.as_weak();
            let st_ref = Rc::clone(&state);
            let tx = update_tx.clone();
            win.on_download_and_restart_update(move || {
                let Some(w) = ww.upgrade() else { return };
                let (info, updater) = {
                    let mut st = st_ref.borrow_mut();
                    if st.update_busy {
                        return;
                    }
                    let Some(info) = st.update_info.clone() else {
                        set_status_tip_timed(&w, &st, "请先检查更新");
                        return;
                    };
                    if !info.has_update {
                        set_status_tip_timed(&w, &st, "已是最新版，无需更新");
                        return;
                    }
                    // 便携版热替换要求目录可写；安装包流程下载到临时目录静默安装，不受此限
                    if info.asset_kind == updater::AssetKind::Portable && !info.can_hot_swap {
                        let reason = info.writable_reason.clone().unwrap_or_else(|| "当前程序目录不可写".to_string());
                        w.set_update_status(SharedString::from(&reason));
                        set_status_tip_timed(&w, &st, reason);
                        return;
                    }
                    st.update_busy = true;
                    (info, Arc::clone(&st.updater))
                };
                w.set_update_busy(true);
                w.set_update_status(SharedString::from("正在下载更新…"));
                let tx = tx.clone();
                std::thread::spawn(move || {
                    let progress_tx = tx.clone();
                    let result = updater::download_update(&updater, &info, move |done, total| {
                        let _ = progress_tx.send(UpdateEvent::Progress(done, total));
                    })
                    .map(|session| session.id);
                    let _ = tx.send(UpdateEvent::Downloaded(result));
                });
            });
        }
        // 定时器随窗口存活：泄漏 Rc 保持轮询（进程生命周期内单例）
        std::mem::forget(update_timer);
    }

    // --- 外观设置回调 ---
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_select_theme_preset(move |key| {
            let Some(w) = ww.upgrade() else { return };
            let st = st_ref.borrow();
            st.db.set_setting("accent_theme", key.as_str());
            refresh_theme(&w, &st);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_toggle_glass(move |checked| {
            let Some(w) = ww.upgrade() else { return };
            let st = st_ref.borrow();
            st.db
                .set_setting("glassmorphic", if checked { "1" } else { "0" });
            refresh_theme(&w, &st);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_archive_dropped_to_category(move |cat_id| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            let paths = std::mem::take(&mut st.pending_dropped_paths);
            w.set_pending_drop_count(0);
            if !paths.is_empty() {
                archive_dropped_paths(&w, &mut st, &paths, cat_id as i64);
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_cancel_dropped_archive(move || {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            st.pending_dropped_paths.clear();
            w.set_pending_drop_count(0);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_toggle_autostart(move |checked| {
            let ok = set_autostart_state(checked);
            if let Some(w) = ww.upgrade() {
                w.set_cur_autostart(get_autostart_state());
                if !ok {
                    let st = st_ref.borrow();
                    set_status_tip_timed(
                        &w,
                        &st,
                        "开机自启设置失败，请检查系统权限或安全软件拦截",
                    );
                }
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_toggle_hotkey(move |checked| {
            let Some(w) = ww.upgrade() else { return };
            let st = st_ref.borrow();
            st.db
                .set_setting("hotkey_enabled", if checked { "1" } else { "0" });
            let preset = st.db.get_setting("hotkey_preset", "alt_q");
            w.set_cur_hotkey_enabled(checked);
            update_global_hotkey(checked, &preset);
            if checked {
                set_status_tip_timed(&w, &st, format!("全局快捷键 {} 已启用", hotkey_label(&preset)));
            } else {
                set_status_tip_timed(&w, &st, "已关闭全局快捷键");
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_select_hotkey_preset(move |preset| {
            let Some(w) = ww.upgrade() else { return };
            let st = st_ref.borrow();
            st.db.set_setting("hotkey_preset", preset.as_str());
            w.set_cur_hotkey_preset(preset.clone());
            let enabled = st.db.get_setting("hotkey_enabled", "1") == "1";
            update_global_hotkey(enabled, preset.as_str());
            set_status_tip_timed(&w, &st, format!("已切换全局快捷键为 {}", hotkey_label(preset.as_str())));
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_toggle_auto_clean(move |checked| {
            let Some(w) = ww.upgrade() else { return };
            let mut st = st_ref.borrow_mut();
            st.auto_clean_duplicates = checked;
            st.db
                .set_setting("auto_clean_duplicates", if checked { "1" } else { "0" });
            w.set_cur_auto_clean(checked);
            if checked {
                set_status_tip_timed(&w, &st, "已开启自动清理重复桌面快捷方式");
                trigger_async_desktop_scan(&mut st, true, false);
            } else {
                set_status_tip_timed(&w, &st, "已关闭自动清理，将保留桌面重复快捷方式");
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_select_bg_mode(move |mode| {
            let Some(w) = ww.upgrade() else { return };
            let st = st_ref.borrow();
            st.db.set_setting("bg_mode", mode.as_str());
            refresh_theme(&w, &st);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_select_bg_preset(move |preset| {
            let Some(w) = ww.upgrade() else { return };
            let st = st_ref.borrow();
            st.db.set_setting("bg_preset_id", preset.as_str());
            refresh_theme(&w, &st);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_pick_wallpaper(move || {
            let Some(w) = ww.upgrade() else { return };
            let hwnd = get_hwnd(&w);
            if let Some(path) = pick_image_file(hwnd) {
                let st = st_ref.borrow();
                st.db.set_setting("bg_image_path", &path);
                st.db.set_setting("bg_mode", "custom");
                refresh_theme(&w, &st);
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_notify_status_tip(move |msg| {
            let Some(w) = ww.upgrade() else { return };
            let st = st_ref.borrow();
            set_status_tip_timed(&w, &st, msg);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_rename_item(move |item_id, new_name| {
            let Some(w) = ww.upgrade() else { return };
            let trimmed = new_name.trim();
            if trimmed.is_empty() {
                let st = st_ref.borrow();
                set_status_tip_timed(&w, &st, "名称不能为空！");
                return;
            }
            let mut st = st_ref.borrow_mut();
            match st.db.update_item_name(item_id as i64, trimmed) {
                Ok(_) => {
                    w.set_show_rename_modal(false);
                    reload_cards(&w, &mut st);
                    set_status_tip_timed(&w, &st, format!("已重命名为【{trimmed}】"));
                }
                Err(e) => set_status_tip_timed(&w, &st, format!("重命名失败: {e}")),
            }
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_change_bg_opacity(move |val| {
            let Some(w) = ww.upgrade() else { return };
            let st = st_ref.borrow();
            let clamped = val.clamp(0.2, 0.9);
            st.db
                .set_setting("bg_overlay_opacity", &format!("{clamped:.2}"));
            w.set_bg_overlay_opacity(clamped);
            w.set_cur_bg_opacity(clamped);
        });
    }
    {
        let ww = win.as_weak();
        let st_ref = Rc::clone(&state);
        win.on_reset_appearance(move || {
            let Some(w) = ww.upgrade() else { return };
            let st = st_ref.borrow();
            st.db.set_setting("bg_image_path", "");
            st.db.set_setting("bg_overlay_opacity", "0.65");
            st.db.set_setting("glassmorphic", "0");
            st.db.set_setting("bg_preset_id", "aurora");
            st.db.set_setting("accent_theme", "sky");
            st.db.set_setting("bg_mode", "default");
            refresh_theme(&w, &st);
        });
    }

    let _ = slint::run_event_loop_until_quit();
    remove_tray_icon();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_fit_window_logical_size_scales_and_clamps() {
        // 1080p@150%: work area 1920x1008 -> logical 1280x672, safe max 1240x640
        let (w, h) = fit_window_logical_size(DEFAULT_WIN_W, DEFAULT_WIN_H, 1920, 1008, 1.5);
        assert_eq!((w, h), (1120.0, 640.0));

        // Old DB saved 1320x820 on 1080p@150% should clamp inside safe work area
        let (w2, h2) = fit_window_logical_size(1320.0, 820.0, 1920, 1008, 1.5);
        assert_eq!((w2, h2), (1240.0, 640.0));

        // 1080p@175%: work area 1920x1008 -> logical 1097x576, safe max 1057x544
        let (w3, h3) = fit_window_logical_size(1320.0, 820.0, 1920, 1008, 1.75);
        assert!(w3 <= 1057.0 && h3 <= 544.0);
        assert!(w3 * 1.75 <= 1920.0 && h3 * 1.75 <= 1008.0);

        // 2K@100%: keeps default size
        let (w4, h4) = fit_window_logical_size(DEFAULT_WIN_W, DEFAULT_WIN_H, 2560, 1392, 1.0);
        assert_eq!((w4, h4), (1120.0, 700.0));
    }
}

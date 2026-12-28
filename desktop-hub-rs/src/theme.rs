use slint::Color;

#[derive(Debug, Clone, Copy)]
pub struct ThemePreset {
    pub key: &'static str,
    pub name: &'static str,
    pub primary: u32,
    pub accent: u32,
    pub pressed: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct BgGradientPreset {
    pub key: &'static str,
    pub name: &'static str,
    pub c0: u32,
    pub c1: u32,
    pub c2: u32,
}

pub const THEME_PRESETS: &[ThemePreset] = &[
    ThemePreset { key: "sky", name: "天际蓝", primary: 0x0284c7, accent: 0x38bdf8, pressed: 0x0369a1 },
    ThemePreset { key: "violet", name: "幻夜紫", primary: 0x7c3aed, accent: 0xa78bfa, pressed: 0x6d28d9 },
    ThemePreset { key: "emerald", name: "极客绿", primary: 0x059669, accent: 0x34d399, pressed: 0x047857 },
    ThemePreset { key: "amber", name: "落日橙", primary: 0xd97706, accent: 0xfbbf24, pressed: 0xb45309 },
    ThemePreset { key: "rose", name: "极光粉", primary: 0xe11d48, accent: 0xfb7185, pressed: 0xbe123c },
    ThemePreset { key: "slate", name: "石墨灰", primary: 0x475569, accent: 0x94a3b8, pressed: 0x334155 },
];

pub const BG_GRADIENT_PRESETS: &[BgGradientPreset] = &[
    BgGradientPreset { key: "aurora", name: "极地幽光", c0: 0x081b29, c1: 0x0f2b46, c2: 0x041525 },
    BgGradientPreset { key: "nebula", name: "星云深邃", c0: 0x130924, c1: 0x20103c, c2: 0x0c0517 },
    BgGradientPreset { key: "ocean", name: "深蓝秘境", c0: 0x051329, c1: 0x0a2540, c2: 0x030e1f },
    BgGradientPreset { key: "charcoal", name: "黑曜金属", c0: 0x111318, c1: 0x1c202a, c2: 0x0e1015 },
];

pub fn find_theme(key: &str) -> ThemePreset {
    THEME_PRESETS
        .iter()
        .copied()
        .find(|t| t.key == key)
        .unwrap_or(THEME_PRESETS[0])
}

pub fn find_bg_preset(key: &str) -> BgGradientPreset {
    BG_GRADIENT_PRESETS
        .iter()
        .copied()
        .find(|p| p.key == key)
        .unwrap_or(BG_GRADIENT_PRESETS[0])
}

pub fn rgb(hex: u32) -> Color {
    Color::from_rgb_u8(((hex >> 16) & 0xff) as u8, ((hex >> 8) & 0xff) as u8, (hex & 0xff) as u8)
}

pub fn rgba(hex: u32, alpha_f32: f32) -> Color {
    let a = (alpha_f32.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color::from_argb_u8(a, ((hex >> 16) & 0xff) as u8, ((hex >> 8) & 0xff) as u8, (hex & 0xff) as u8)
}

pub struct PanelColors {
    pub window_bg: Color,
    pub title: Color,
    pub cat: Color,
    pub drawer: Color,
    pub card: Color,
    pub card_hover: Color,
    pub bottom: Color,
    pub popover: Color,
    pub surface_elevated: Color,
    pub border_subtle: Color,
    pub border_default: Color,
    pub accent_soft: Color,
    pub accent_border: Color,
}

pub fn panel_colors(glassmorphic: bool, bg_mode: &str, accent_hex: u32) -> PanelColors {
    let reveal = bg_mode == "preset" || bg_mode == "custom";

    if reveal && glassmorphic {
        // 渐变 / 自定义壁纸 + 毛玻璃微透质感
        PanelColors {
            window_bg: rgb(0x0a0e17),
            title: rgba(0x0e1525, 0.52),
            cat: rgba(0x0b111f, 0.42),
            drawer: rgba(0x0c1322, 0.48),
            card: rgba(0x131d32, 0.44),
            card_hover: rgba(0x1c2946, 0.68),
            bottom: rgba(0x0e1525, 0.54),
            popover: rgba(0x11192c, 0.92),
            surface_elevated: rgba(0x19233a, 0.62),
            border_subtle: rgba(0xffffff, 0.09),
            border_default: rgba(0xffffff, 0.14),
            accent_soft: rgba(accent_hex, 0.20),
            accent_border: rgba(accent_hex, 0.58),
        }
    } else if reveal {
        // 渐变 / 自定义壁纸 + 标准对比层次
        PanelColors {
            window_bg: rgb(0x0a0e17),
            title: rgba(0x0e1525, 0.72),
            cat: rgba(0x0b111f, 0.60),
            drawer: rgba(0x0c1322, 0.66),
            card: rgba(0x131d32, 0.60),
            card_hover: rgba(0x1c2946, 0.78),
            bottom: rgba(0x0e1525, 0.74),
            popover: rgba(0x11192c, 0.95),
            surface_elevated: rgba(0x182238, 0.78),
            border_subtle: rgba(0x94a3b8, 0.14),
            border_default: rgba(0x94a3b8, 0.22),
            accent_soft: rgba(accent_hex, 0.19),
            accent_border: rgba(accent_hex, 0.55),
        }
    } else if glassmorphic {
        // 默认背景 + 内部微透质感
        PanelColors {
            window_bg: rgb(0x090d16),
            title: rgba(0x0f1626, 0.86),
            cat: rgba(0x0d1322, 0.74),
            drawer: rgba(0x0d1424, 0.78),
            card: rgba(0x141d32, 0.76),
            card_hover: rgba(0x1c2844, 0.90),
            bottom: rgba(0x0f1626, 0.86),
            popover: rgba(0x121b2f, 0.96),
            surface_elevated: rgba(0x19233a, 0.86),
            border_subtle: rgba(0xffffff, 0.08),
            border_default: rgba(0xffffff, 0.13),
            accent_soft: rgba(accent_hex, 0.17),
            accent_border: rgba(accent_hex, 0.52),
        }
    } else {
        // 默认黑曜石（4 级明度阶梯，稳重克制）
        PanelColors {
            window_bg: rgb(0x0a0e17),
            title: rgb(0x0f1626),
            cat: rgb(0x0d1322),
            drawer: rgb(0x0d1423),
            card: rgb(0x141d31),
            card_hover: rgb(0x1b2742),
            bottom: rgb(0x0f1626),
            popover: rgb(0x131c30),
            surface_elevated: rgb(0x182238),
            border_subtle: rgba(0x94a3b8, 0.13),
            border_default: rgba(0x94a3b8, 0.22),
            accent_soft: rgba(accent_hex, 0.16),
            accent_border: rgba(accent_hex, 0.50),
        }
    }
}

pub struct IconEntry {
    pub key: &'static str,
    pub label: &'static str,
    pub svg_path: &'static str,
}

// 36 个预设图标：兼容数据库中的旧 Emoji key，渲染为 Crisp 24x24 SVG 矢量路径
pub const PRESET_ICONS: &[IconEntry] = &[
    IconEntry { key: "🛠️", label: "开发工具", svg_path: "M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z" },
    IconEntry { key: "💻", label: "电脑终端", svg_path: "M20 16V7a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v9m16 0H4m16 0 1.28 2.55a1 1 0 0 1-.9 1.45H3.62a1 1 0 0 1-.9-1.45L4 16" },
    IconEntry { key: "🚀", label: "快速启动", svg_path: "M4.5 16.5c-1.5 1.26-2 5-2 5s3.74-.5 5-2c.71-.84.7-2.13-.09-2.91a2.18 2.18 0 0 0-2.91-.09z M12 15l-3-3a22 22 0 0 1 2-3.95A12.88 12.88 0 0 1 22 2c0 2.72-.78 7.5-6 11a22.35 22.35 0 0 1-4 2z" },
    IconEntry { key: "💬", label: "办公通讯", svg_path: "M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" },
    IconEntry { key: "🌐", label: "系统网络", svg_path: "M12 2a10 10 0 1 0 10 10A10 10 0 0 0 12 2z M2 12h20 M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z" },
    IconEntry { key: "📂", label: "常用目录", svg_path: "M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" },
    IconEntry { key: "📄", label: "业务文档", svg_path: "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z M14 2v6h6 M16 13H8 M16 17H8 M10 9H8" },
    IconEntry { key: "📦", label: "安装包", svg_path: "M16.5 9.4 7.55 4.24 M21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16z M3.27 6.96 12 12.01l8.73-5.05 M12 22.08V12" },
    IconEntry { key: "📊", label: "数据报表", svg_path: "M3 3v18h18 M18 17V9 M13 17V5 M8 17v-3" },
    IconEntry { key: "🎨", label: "设计素材", svg_path: "M12 2a10 10 0 0 0 0 20 2 2 0 0 0 2-2v-1a2 2 0 0 1 2-2h1a5 5 0 0 0 0-10z" },
    IconEntry { key: "🎮", label: "娱乐休闲", svg_path: "M6 11h4 M8 9v4 M15 12h.01 M18 10h.01 M17.32 5H6.68a4 4 0 0 0-3.978 3.59c-.006.052-.01.101-.017.152C2.604 9.416 2 14.456 2 16a3 3 0 0 0 3 3c1 0 1.5-.5 2-1l1.414-1.414A2 2 0 0 1 9.828 16h4.344a2 2 0 0 1 1.414.586L17 18c.5.5 1 1 2 1a3 3 0 0 0 3-3c0-1.545-.604-6.584-.685-7.258-.007-.05-.011-.1-.017-.151A4 4 0 0 0 17.32 5z" },
    IconEntry { key: "🎵", label: "媒体音乐", svg_path: "M9 18V5l12-2v13 M9 18a3 3 0 1 1-6 0 3 3 0 0 1 6 0z M21 16a3 3 0 1 1-6 0 3 3 0 0 1 6 0z" },
    IconEntry { key: "📝", label: "笔记记录", svg_path: "M12 20h9 M16.5 3.5a2.12 2.12 0 0 1 3 3L7 19l-4 1 1-4Z" },
    IconEntry { key: "💼", label: "办公事务", svg_path: "M16 20V4a2 2 0 0 0-2-2h-4a2 2 0 0 0-2 2v16 M20 6H4a2 2 0 0 0-2 2v10a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2z" },
    IconEntry { key: "💰", label: "财务金融", svg_path: "M12 2v20 M17 5H9.5a3.5 3.5 0 0 0 0 7h5a3.5 3.5 0 0 1 0 7H6" },
    IconEntry { key: "⚙️", label: "系统设置", svg_path: "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6z M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z" },
    IconEntry { key: "📌", label: "置顶常用", svg_path: "M12 17v5 M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z" },
    IconEntry { key: "💡", label: "灵感创意", svg_path: "M15 14c.2-1 .7-1.7 1.5-2.5 1-.9 1.5-2.2 1.5-3.5A6 6 0 0 0 6 8c0 1 .2 2.2 1.5 3.5.7.7 1.3 1.5 1.5 2.5 M9 18h6 M10 22h4" },
    IconEntry { key: "⭐", label: "星标收藏", svg_path: "M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01L12 2z" },
    IconEntry { key: "🔥", label: "高频热点", svg_path: "M8.5 14.5A2.5 2.5 0 0 0 11 12c0-1.38-.5-2-1-3-1.072-2.143-.224-4.054 2-6 .5 2.5 2 4.9 4 6.5 2 1.6 3 3.5 3 5.5a7 7 0 1 1-14 0c0-1.153.433-2.294 1-3a2.5 2.5 0 0 0 2.5 2.5z" },
    IconEntry { key: "🛡️", label: "安全防护", svg_path: "M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10z" },
    IconEntry { key: "🔧", label: "实用工具", svg_path: "M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z" },
    IconEntry { key: "🏷️", label: "分类标签", svg_path: "M12 2H2v10l9.29 9.29c.94.94 2.48.94 3.42 0l6.58-6.58c.94-.94.94-2.48 0-3.42L12 2z M7 7h.01" },
    IconEntry { key: "🎯", label: "目标项目", svg_path: "M12 2a10 10 0 1 0 10 10A10 10 0 0 0 12 2z M12 6a6 6 0 1 0 6 6 6 6 0 0 0-6-6z M12 10a2 2 0 1 0 2 2 2 2 0 0 0-2-2z" },
    IconEntry { key: "🤖", label: "AI 工具", svg_path: "M12 8V4H8 M4 8h16v12H4z M2 14h2 M20 14h2 M15 13v2 M9 13v2" },
    IconEntry { key: "📈", label: "增长分析", svg_path: "M22 7 13.5 15.5 8.5 10.5 2 17 M16 7h6v6" },
    IconEntry { key: "📚", label: "知识文档", svg_path: "M4 19.5v-15A2.5 2.5 0 0 1 6.5 2H20v20H6.5a2.5 2.5 0 0 1 0-5H20" },
    IconEntry { key: "☕", label: "日常摸鱼", svg_path: "M17 8h1a4 4 0 1 1 0 8h-1 M3 8h14v9a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4Z M6 2v4 M10 2v4 M14 2v4" },
    IconEntry { key: "📸", label: "截图影像", svg_path: "M14.5 4h-5L7 7H4a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V9a2 2 0 0 0-2-2h-3l-2.5-3z M12 16a3 3 0 1 0 0-6 3 3 0 0 0 0 6z" },
    IconEntry { key: "🎬", label: "视频剪辑", svg_path: "M2 7h20v13H2z M2 7l3-4h4l-3 4 M9 7l3-4h4l-3 4 M16 7l3-4h3l-3 4" },
    IconEntry { key: "🧩", label: "插件扩展", svg_path: "M19.439 7.85c-.049.322.059.648.289.878l1.568 1.568c.47.47.706 1.087.706 1.704s-.235 1.233-.706 1.704l-1.611 1.611a.98.98 0 0 1-.837.276c-.47-.07-.802-.48-.968-.925a2.501 2.501 0 1 0-3.214 3.214c.446.166.855.497.925.968a.979.979 0 0 1-.276.837l-1.61 1.61a2.404 2.404 0 0 1-1.705.707 2.402 2.402 0 0 1-1.704-.706l-1.568-1.568a1.026 1.026 0 0 0-.877-.29c-.493.074-.84.504-1.02.968a2.5 2.5 0 1 1-3.237-3.237c.464-.18.894-.527.967-1.02a1.026 1.026 0 0 0-.289-.877l-1.568-1.568A2.402 2.402 0 0 1 1.998 12c0-.617.236-1.234.706-1.704L4.23 8.77c.24-.24.581-.353.917-.303.515.077.877.528 1.073 1.01a2.5 2.5 0 1 0 3.259-3.259c-.482-.196-.933-.558-1.01-1.073-.05-.336.062-.676.303-.917l1.525-1.525A2.402 2.402 0 0 1 12 1.998c.617 0 1.234.236 1.704.706l1.568 1.568c.23.23.556.338.877.29.493-.074.84-.504 1.02-.968a2.5 2.5 0 1 1 3.237 3.237c-.464.18-.894.527-.967 1.02Z" },
    IconEntry { key: "🏆", label: "荣誉精选", svg_path: "M6 9H4.5a2.5 2.5 0 0 1 0-5H6 M18 9h1.5a2.5 2.5 0 0 0 0-5H18 M4 22h16 M10 14.66V17c0 .55-.47.98-.97 1.21C7.85 18.75 7 20.24 7 22 M14 14.66V17c0 .55.47.98.97 1.21C16.15 18.75 17 20.24 17 22 M18 2H6v7a6 6 0 0 0 12 0V2Z" },
    IconEntry { key: "🔑", label: "账号凭证", svg_path: "M2 18v3c0 .6.4 1 1 1h4v-3h3v-3h2l1.4-1.4a6.5 6.5 0 1 0-4-4Z M16.5 7.5h.01" },
    IconEntry { key: "📱", label: "移动相关", svg_path: "M7 2h10a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2z M12 18h.01" },
    IconEntry { key: "🖥️", label: "桌面应用", svg_path: "M3 4h18v12H3z M8 20h8 M12 16v4" },
    IconEntry { key: "🗂️", label: "归档索引", svg_path: "M3 4h18v4H3z M5 8v10a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8 M10 12h4" },
];

pub fn icon_svg_path(key: &str) -> &'static str {
    if key == "📁" {
        return "M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z";
    }
    if key == "🌟" {
        return "M12 2l3.09 6.26L22 9.27l-5 4.87 1.18 6.88L12 17.77l-6.18 3.25L7 14.14 2 9.27l6.91-1.01L12 2z";
    }
    PRESET_ICONS
        .iter()
        .find(|e| e.key == key)
        .map(|e| e.svg_path)
        .unwrap_or("M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z")
}

// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (c) 2026 Kan-Ru Chen

use chewing_tip_core::config::ChewingTsfConfig;
use windows_registry::CURRENT_USER;

#[derive(Debug, Default, Clone, PartialEq)]
pub(crate) enum WindowsTheme {
    Light,
    Dark,
    #[default]
    Unknown,
}

pub(crate) struct ThemeDetector;

impl ThemeDetector {
    const PERSONALIZE_KEY: &'static str =
        r"SOFTWARE\Microsoft\Windows\CurrentVersion\Themes\Personalize";

    /// Detect current Windows theme
    pub(crate) fn detect_theme() -> WindowsTheme {
        Self::get_system_theme()
            .unwrap_or_else(|| Self::get_app_theme().unwrap_or(WindowsTheme::Light))
    }

    /// Get system-wide theme setting (taskbar, start menu, etc.)
    pub(crate) fn get_system_theme() -> Option<WindowsTheme> {
        Self::read_theme_value("SystemUsesLightTheme")
    }

    /// Get application theme setting
    pub(crate) fn get_app_theme() -> Option<WindowsTheme> {
        Self::read_theme_value("AppsUseLightTheme")
    }

    fn read_theme_value(value_name: &str) -> Option<WindowsTheme> {
        CURRENT_USER
            .open(Self::PERSONALIZE_KEY)
            .and_then(|key| key.get_u32(value_name))
            .map(|value| match value {
                0 => WindowsTheme::Dark,
                1 => WindowsTheme::Light,
                _ => WindowsTheme::Unknown,
            })
            .ok()
    }

    /// Get detailed theme information
    pub(crate) fn get_theme_info() -> ThemeInfo {
        ThemeInfo {
            system_theme: Self::get_system_theme().unwrap_or(WindowsTheme::Unknown),
            app_theme: Self::get_app_theme().unwrap_or(WindowsTheme::Unknown),
            overall_theme: Self::detect_theme(),
        }
    }
}

#[allow(unused)]
#[derive(Debug)]
pub(crate) struct ThemeInfo {
    pub system_theme: WindowsTheme,
    pub app_theme: WindowsTheme,
    pub overall_theme: WindowsTheme,
}

/// 會影響配色的系統設定。
#[derive(Debug, Default)]
pub(crate) struct SystemColors {
    /// 應用程式模式。候選視窗顯示在應用程式中，所以不看工作列使用的系統模式。
    pub(crate) app: WindowsTheme,
    /// 強調色，依序為紅、綠、藍。
    pub(crate) accent: Option<[u8; 3]>,
}

impl SystemColors {
    const DWM_KEY: &'static str = r"SOFTWARE\Microsoft\Windows\DWM";

    pub(crate) fn read() -> SystemColors {
        Self::from_registry(|key, name| {
            let key = CURRENT_USER.open(key).ok()?;
            key.get_u32(name).ok()
        })
    }

    /// `get` 依機碼路徑與名稱讀取數值。
    fn from_registry(get: impl Fn(&str, &str) -> Option<u32>) -> SystemColors {
        let app = match get(ThemeDetector::PERSONALIZE_KEY, "AppsUseLightTheme") {
            Some(0) => WindowsTheme::Dark,
            Some(1) => WindowsTheme::Light,
            _ => WindowsTheme::Unknown,
        };
        // 格式為 AABBGGRR
        let accent = get(Self::DWM_KEY, "AccentColor").map(|abgr| {
            let [r, g, b, _] = abgr.to_le_bytes();
            [r, g, b]
        });
        SystemColors { app, accent }
    }
}

/// 候選視窗與通知視窗的配色，格式皆為 RRGGBBAA。
#[derive(Debug, Clone)]
pub(crate) struct Palette {
    pub(crate) fg: String,
    pub(crate) bg: String,
    pub(crate) highlight_fg: String,
    pub(crate) highlight_bg: String,
    pub(crate) border: String,
    pub(crate) selkey: String,
    /// 反白那一格的選字編號。
    pub(crate) highlight_selkey: String,
    pub(crate) notify_fg: String,
    pub(crate) notify_bg: String,
    pub(crate) notify_border: String,
}

/// 依設定與系統顏色決定配色。
///
/// 深淺兩組顏色與設定程式的「深色主題」、「淺色主題」相同。
pub(crate) fn palette(cfg: &ChewingTsfConfig, system: &SystemColors) -> Palette {
    if !cfg.follow_system_colors {
        return Palette {
            fg: cfg.font_fg_color.clone(),
            bg: cfg.font_bg_color.clone(),
            highlight_fg: cfg.font_highlight_fg_color.clone(),
            highlight_bg: cfg.font_highlight_bg_color.clone(),
            border: cfg.cand_list_border_color.clone(),
            selkey: cfg.font_number_fg_color.clone(),
            highlight_selkey: cfg.font_number_fg_color.clone(),
            notify_fg: cfg.notify_fg_color.clone(),
            notify_bg: cfg.notify_bg_color.clone(),
            notify_border: cfg.notify_border_color.clone(),
        };
    }
    let [fg, bg, highlight_bg, border, selkey, notify_bg] = match system.app {
        WindowsTheme::Dark => [
            "EEEEEEFF", "333333FF", "111111FF", "222222FF", "8C8DFFFF", "333333FF",
        ],
        WindowsTheme::Light | WindowsTheme::Unknown => [
            "000000FF", "FAFAFAFF", "000000FF", "D6D9DBFF", "0000FFFF", "FCFBDAFF",
        ],
    }
    .map(str::to_owned);
    let (highlight_fg, highlight_bg) = match system.accent {
        Some(accent @ [r, g, b]) => (text_on(accent), format!("{r:02X}{g:02X}{b:02X}FF")),
        None => ("FFFFFFFF", highlight_bg),
    };
    Palette {
        highlight_fg: highlight_fg.to_owned(),
        highlight_selkey: highlight_fg.to_owned(),
        highlight_bg,
        notify_fg: fg.clone(),
        notify_border: border.clone(),
        fg,
        bg,
        border,
        selkey,
        notify_bg,
    }
}

/// 在底色上看得清楚的文字顏色。
///
/// 白字的對比達到 WCAG AA 的 4.5 時使用白字，與 Windows 在強調色上的做法相同。
fn text_on(background: [u8; 3]) -> &'static str {
    let [r, g, b] = background.map(|value| {
        let value = f64::from(value) / 255.0;
        if value <= 0.04045 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    });
    let luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let white = 1.05 / (luminance + 0.05);
    let black = (luminance + 0.05) / 0.05;
    if white >= 4.5 || white >= black {
        "FFFFFFFF"
    } else {
        "000000FF"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_theme_detection() {
        let theme = ThemeDetector::detect_theme();
        assert!(matches!(
            theme,
            WindowsTheme::Light | WindowsTheme::Dark | WindowsTheme::Unknown
        ));
    }

    #[test]
    fn test_theme_info() {
        let info = ThemeDetector::get_theme_info();
        // Should not panic and return valid enum variants
        println!("{:?}", info);
    }

    fn custom() -> ChewingTsfConfig {
        ChewingTsfConfig {
            font_bg_color: "12345678".to_owned(),
            font_highlight_bg_color: "ABCDEFFF".to_owned(),
            notify_bg_color: "87654321".to_owned(),
            ..ChewingTsfConfig::default()
        }
    }

    fn following() -> ChewingTsfConfig {
        ChewingTsfConfig {
            follow_system_colors: true,
            ..custom()
        }
    }

    fn system(app: WindowsTheme, accent: Option<[u8; 3]>) -> SystemColors {
        SystemColors { app, accent }
    }

    #[test]
    fn app_mode_decides_not_system_mode() {
        let dark = SystemColors::from_registry(|_, name| match name {
            "AppsUseLightTheme" => Some(0),
            "SystemUsesLightTheme" => Some(1),
            _ => None,
        });
        assert_eq!(WindowsTheme::Dark, dark.app);
    }

    #[test]
    fn accent_is_stored_as_abgr() {
        let colors =
            SystemColors::from_registry(|_, name| (name == "AccentColor").then_some(0xFF98_1788));
        assert_eq!(Some([0x88, 0x17, 0x98]), colors.accent);
    }

    #[test]
    fn follows_system() {
        let accent = Some([0x88, 0x17, 0x98]);
        let dark = palette(&following(), &system(WindowsTheme::Dark, accent));
        assert_eq!("333333FF", dark.bg);
        assert_eq!("EEEEEEFF", dark.fg);
        assert_eq!("333333FF", dark.notify_bg);
        assert_eq!("881798FF", dark.highlight_bg);
        assert_eq!("FFFFFFFF", dark.highlight_fg);
        // 藍色的編號在強調色上看不清楚
        assert_eq!(dark.highlight_fg, dark.highlight_selkey);
        let light = palette(&following(), &system(WindowsTheme::Light, accent));
        assert_eq!("FAFAFAFF", light.bg);
        assert_eq!("000000FF", light.fg);
        assert_eq!("881798FF", light.highlight_bg);
    }

    #[test]
    fn bright_accent_uses_black_text() {
        for (accent, text) in [
            ([0xFF, 0xB9, 0x00], "000000FF"),
            ([0xFF, 0xFF, 0xFF], "000000FF"),
            ([0x00, 0x78, 0xD4], "FFFFFFFF"),
            ([0x00, 0x00, 0x00], "FFFFFFFF"),
        ] {
            let colors = palette(&following(), &system(WindowsTheme::Dark, Some(accent)));
            assert_eq!(text, colors.highlight_fg, "{accent:02X?}");
        }
    }

    #[test]
    fn missing_values_use_light_theme() {
        let missing = SystemColors::from_registry(|_, _| None);
        let colors = palette(&following(), &missing);
        assert_eq!("FAFAFAFF", colors.bg);
        assert_eq!("000000FF", colors.highlight_bg);
        assert_eq!("FFFFFFFF", colors.highlight_fg);
    }

    #[test]
    fn disabled_keeps_custom_colors() {
        let dark = system(WindowsTheme::Dark, Some([1, 2, 3]));
        let colors = palette(&custom(), &dark);
        assert_eq!("12345678", colors.bg);
        assert_eq!("ABCDEFFF", colors.highlight_bg);
        assert_eq!("87654321", colors.notify_bg);
        assert_eq!(colors.selkey, colors.highlight_selkey);
    }
}

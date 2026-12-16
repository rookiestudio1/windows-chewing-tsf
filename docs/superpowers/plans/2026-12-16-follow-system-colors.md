# 候選視窗配色跟隨 Windows Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 候選與通知視窗可以跟隨 Windows 的深淺色與強調色。

**Architecture:** 輸入法每次顯示視窗時讀取系統設定，由 `theme.rs` 的純函式產生一組配色。設定程式只儲存是否跟隨。

**Tech Stack:** Rust（chewing_tip）、React＋Fluent UI

**Spec:** `docs/superpowers/specs/2026-12-16-follow-system-colors-design.md`

## Global Constraints

- 分支、推送、WSL、編譯與 commit 的規定同 `2026-12-16-mixed-english.md`。
- 新設定 `follow_system_colors` 預設為假；為假時配色與目前完全相同。
- 深淺色只看 `AppsUseLightTheme`（應用程式模式），不看 `SystemUsesLightTheme`。現有的 `detect_theme()` 以系統模式優先，供工作列圖示使用，不可用在這裡，也不可修改。
- 不覆寫使用者原本的顏色設定。

## Review Focus

1. 應用程式模式與系統模式不同時，採用應用程式模式。（Task 1）
2. 強調色很亮或很暗時，反白的文字仍看得清楚。（Task 1）
3. 讀不到登錄檔（例如受限制的 App）時仍有合理配色。（Task 1）

---

### Task 1: 輸入法

**Files:**
- Modify: `crates/chewing_tip_core/src/config.rs`、`tip/src/text_service/theme.rs`、`tip/src/text_service/chewing.rs`（`styled_model` 與通知視窗）

**Interfaces:**
- Produces: `ChewingTsfConfig.follow_system_colors: bool`；

```rust
pub(crate) struct SystemColors { pub(crate) app: WindowsTheme, pub(crate) accent: Option<[u8; 3]> }
impl SystemColors {
    pub(crate) fn read() -> SystemColors;
    /// `get(機碼路徑, 名稱)`，測試時可以替換。
    fn from_registry(get: impl Fn(&str, &str) -> Option<u32>) -> SystemColors;
}
/// 視窗使用的配色，皆為 RRGGBBAA。
pub(crate) struct Palette { fg, bg, highlight_fg, highlight_bg, border, selkey, notify_fg, notify_bg, notify_border: String }
pub(crate) fn palette(cfg: &ChewingTsfConfig, system: &SystemColors) -> Palette;
```

深淺色的值取自設定程式 `App.tsx` 的 `selectColorTheme`：深色 `EEEEEEFF 333333FF`，框線 `222222FF`，反白 `FFFFFFFF`／`111111FF`，編號 `8C8DFFFF`，通知 `EEEEEEFF 333333FF 222222FF`；淺色 `000000FF FAFAFAFF`，框線 `D6D9DBFF`，反白 `FFFFFFFF`／`000000FF`，編號 `0000FFFF`，通知 `000000FF FCFBDAFF D6D9DBFF`。強調色為 `HKCU\Software\Microsoft\Windows\DWM` 的 `AccentColor`，格式 `AABBGGRR`。

- [ ] **Step 1: 寫失敗的測試**（`theme.rs`）

```rust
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
    let colors = SystemColors::from_registry(|_, name| (name == "AccentColor").then_some(0xFF98_1788));
    assert_eq!(Some([0x88, 0x17, 0x98]), colors.accent);
}
```

  另外：`follows_system`（深色＋紫色：`bg == "333333FF"`、`highlight_bg == "881798FF"`、`highlight_fg == "FFFFFFFF"`）、`bright_accent_uses_black_text`（`[0xFF, 0xB9, 0x00]` 的文字為 `000000FF`）、`missing_values_use_light_theme`、`disabled_keeps_custom_colors`。`config.rs`：`follow_system_colors_round_trip`、缺少欄位時為假。

- [ ] **Step 2: 執行** `cargo test -p chewing_tip -p chewing_tip_core theme follow`（分兩次執行），Expected: 編譯失敗。
- [ ] **Step 3: 實作**。文字顏色選 WCAG 對比較高的黑或白。`styled_model` 與通知視窗改用 `palette`；只有開啟時才讀登錄檔。
- [ ] **Step 4: 執行** `cargo test -p chewing_tip -p chewing_tip_core`，Expected: 全部通過。
- [ ] **Step 5: Commit** `feat: let the candidate window follow Windows colors`

### Task 2: 設定程式

**Files:**
- Create: `src/colors.ts`、`tests/colors.test.ts`
- Modify: `src/App.tsx`、`src/config.tsx`（`follow_system_colors: boolean`）

**Interfaces:**
- Produces: `themeOf(config): "system" | "dark" | "light" | "custom"`、`withTheme(config, theme)`，由 `App.tsx` 現有的 `determineColorTheme` 與 `selectColorTheme` 移出。

- [ ] **Step 1: 寫失敗的測試**：選 `system` 只改 `follow_system_colors`，其他顏色不變；選 `dark`、`light`、`custom` 時設為假；`themeOf` 在跟隨時一律為 `system`；由 `system` 改選 `custom` 時恢復原本的自訂顏色。
- [ ] **Step 2: 執行** `npm test`，Expected: 失敗。
- [ ] **Step 3: 實作**。選單第一項為「跟隨 Windows」。選取時停用進階設定中的顏色欄位，並在選單下方說明「顏色依照 Windows 的應用程式模式與強調色」。先以 modern-web-guidance 查詢表單做法。
- [ ] **Step 4: 執行** `npm test`、`npm run build`，Expected: 通過。以 DevTools 協定操作：選擇、存檔、重新開啟、改回自訂，確認設定檔內容；連線時要排除 `#about` 視窗。
- [ ] **Step 5: 文件**：README、CHANGELOG 加入說明。**Commit** `feat: add a theme that follows Windows`

### Task 3: 畫面確認

- [ ] 以臨時程式畫出深色與淺色、三種強調色的候選視窗並截圖檢查文字是否清楚。不可更改使用者的 Windows 設定。實機切換由使用者在安裝後確認。

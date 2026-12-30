// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (c) 2026 Kan-Ru Chen

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::ffi::c_void;
use std::mem;
use std::rc::{Rc, Weak};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use chewing::editor::zhuyin_layout::{self, KeyboardLayoutCompat, SyllableEditor};
use chewing::editor::{
    CharacterForm, Editor, EditorKeyBehavior, LanguageMode, UserPhraseAddDirection,
};
use chewing::input::keycode::Keycode;
use chewing::input::keymap::{
    INVERTED_COLEMAK_DH_ANSI_MAP, INVERTED_COLEMAK_DH_ORTH_MAP, INVERTED_COLEMAK_MAP,
    INVERTED_DVORAK_MAP, INVERTED_QGMLWY_MAP, INVERTED_WORKMAN_MAP,
};
use chewing::input::keysym::{
    Keysym, SYM_CAPSLOCK, SYM_LEFTALT, SYM_LEFTCTRL, SYM_LEFTSHIFT, SYM_RIGHTALT, SYM_RIGHTCTRL,
    SYM_RIGHTSHIFT, SYM_SPACE,
};
use chewing::input::{KeyState, KeyboardEvent, keycode, keysym};
use chewing::zhuyin::Syllable;
use chewing_tip_core::config::{ChewingTsfConfig, Config, in_msix};
use chewing_tip_core::shell::{migrate_user_dir, open_url, should_migrate_user_dir};
use log::{debug, error, info};
use scoped_error::impl_context_error;
use scoped_error::{ErrorExt, expect_error};
use windows::Win32::Foundation::{GetLastError, HINSTANCE, POINT, RECT};
use windows::Win32::System::Diagnostics::Debug::MessageBeep;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::TextServices::{
    GUID_COMPARTMENT_EMPTYCONTEXT, GUID_COMPARTMENT_KEYBOARD_DISABLED,
    GUID_COMPARTMENT_KEYBOARD_OPENCLOSE, GUID_LBI_INPUTMODE, GUID_PROP_ATTRIBUTE,
    ITfCompartmentMgr, ITfCompositionSink, ITfContext, TF_ATTR_INPUT, TF_DISPLAYATTRIBUTE,
    TF_ES_ASYNC, TF_ES_READ, TF_ES_READWRITE, TF_ES_SYNC, TF_LBI_STYLE_BTN_BUTTON,
    TF_LBI_STYLE_BTN_MENU, TF_LS_DOT, TF_LS_SOLID, TF_SD_READONLY,
};
use windows::Win32::UI::TextServices::{
    ITfComposition, ITfLangBarItemButton, ITfLangBarItemMgr, ITfRange, ITfSource, ITfTextEditSink,
    ITfThreadMgr,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CheckMenuItem, EnableMenuItem, GetCursorPos, HICON, HMENU, MB_ICONWARNING, MF_CHECKED,
    MF_ENABLED, MF_GRAYED, MF_UNCHECKED, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_LEFTBUTTON,
    TPM_NONOTIFY, TPM_RETURNCMD, TrackPopupMenu,
};
use windows_core::{ComObject, ComObjectInner, GUID, HSTRING, Interface};
use zhconv::{Variant, zhconv};

use super::CommandType;
use super::GUID_INPUT_DISPLAY_ATTRIBUTE_1;
use super::GUID_INPUT_DISPLAY_ATTRIBUTE_2;
use super::display_attribute::register_display_attribute;
use super::edit_session::InsertText;
use super::edit_session::{
    Caret, EndComposition, FollowCaret, SelectionRect, SetCompositionString,
};
use super::key_event::SystemKeyboardEvent;
use super::lang_bar::LangBarButton;
use super::menu::Menu;
use super::predictor::{MAX_PREDICTIONS, PredictKey, Predictor};
use super::preedit::{
    apply_layout_options, engine_kind, interrupted_text, is_edit_key, keeps_shift_letter,
    render_preedit,
};
use super::resources::*;
use super::shared_mode::{self, SHARED_LANG_MODE};
use super::theme::{Palette, SystemColors, ThemeDetector, WindowsTheme, palette};
use super::ui_elements::{CandidateList, FilterKeyResult, Model, Notification, NotificationModel};
use crate::com::G_HINSTANCE;
use crate::keybind::Keybinding;
use crate::text_service::TextService;
use crate::text_service::edit_session::request_edit_session;
use crate::text_service::icons::LangIconSet;
use crate::text_service::key_event::{KeymapOp, SimulatedKeyboard};
use crate::text_service::lang_bar::LangBarFactory;
use crate::ui::gfx::color_s;

const GUID_MODE_BUTTON: GUID = GUID::from_u128(0xB59D51B9_B832_40D2_9A8D_56959372DDC7);
const GUID_SHAPE_TYPE_BUTTON: GUID = GUID::from_u128(0x5325DBF5_5FBE_467B_ADF0_2395BE9DD2BB);
const GUID_SETTINGS_BUTTON: GUID = GUID::from_u128(0x4FAFA520_2104_407E_A532_9F1AAB7751CD);

pub(crate) const CLSID_TEXT_SERVICE: GUID = GUID::from_u128(0x13F2EF08_575C_4D8C_88E0_F67BB8052B84);

impl_context_error!(TsfError);

const SEL_KEYS: [&str; 6] = [
    "1234567890",
    "asdfghjkl;",
    "asdfzxcv89",
    "asdfjkl789",
    "aoeuhtn789",
    "1234qweras",
];

#[derive(Debug)]
enum ShiftKeyState {
    Down(Instant),
    Consumed,
    Up,
}

impl ShiftKeyState {
    fn release(&mut self) -> Option<Duration> {
        let duration = match self {
            ShiftKeyState::Down(instant) => Some(instant.elapsed()),
            ShiftKeyState::Consumed | ShiftKeyState::Up => None,
        };
        *self = ShiftKeyState::Up;
        duration
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TsfLangMode {
    Chinese,
    English,
    DisabledChinese,
    DisabledEnglish,
}

impl TsfLangMode {
    fn is_disabled(&self) -> bool {
        matches!(
            self,
            TsfLangMode::DisabledChinese | TsfLangMode::DisabledEnglish
        )
    }
    pub(super) fn is_chinese(&self) -> bool {
        matches!(self, TsfLangMode::Chinese | TsfLangMode::DisabledChinese)
    }
    /// 換成中文或英文，鍵盤關閉時維持關閉。
    pub(super) fn with_chinese(self, chinese: bool) -> TsfLangMode {
        match (self.is_disabled(), chinese) {
            (false, true) => TsfLangMode::Chinese,
            (false, false) => TsfLangMode::English,
            (true, true) => TsfLangMode::DisabledChinese,
            (true, false) => TsfLangMode::DisabledEnglish,
        }
    }
    /// 啟用輸入法時的模式。`shared` 為共用的狀態，沒有時使用設定的預設值。
    pub(super) fn initial(shared: Option<bool>, default_english: bool) -> TsfLangMode {
        TsfLangMode::Chinese.with_chinese(shared.unwrap_or(!default_english))
    }
}

impl From<TsfLangMode> for LanguageMode {
    fn from(value: TsfLangMode) -> Self {
        match value {
            TsfLangMode::Chinese => LanguageMode::Chinese,
            TsfLangMode::English => LanguageMode::English,
            TsfLangMode::DisabledChinese => LanguageMode::Chinese,
            TsfLangMode::DisabledEnglish => LanguageMode::English,
        }
    }
}

impl PartialEq<LanguageMode> for TsfLangMode {
    fn eq(&self, other: &LanguageMode) -> bool {
        matches!(
            (self, other),
            (TsfLangMode::Chinese, LanguageMode::Chinese)
                | (TsfLangMode::English, LanguageMode::English)
        )
    }
}

#[derive(Clone)]
pub(super) struct CompositionString {
    pub(super) commit: String,
    pub(super) preedit: String,
    pub(super) segments: Vec<(usize, usize)>,
    pub(super) cursor: usize,
    /// 第一段使用第幾種底線，之後輪流使用。
    pub(super) first_attribute: usize,
    /// 寫入後要移到這個位置（UTF-16）下方的候選視窗。
    pub(super) anchor: Option<(usize, ComObject<CandidateList>)>,
}

impl CompositionString {
    /// 只送出文字，組字區清空。
    pub(super) fn committed(commit: String) -> CompositionString {
        CompositionString {
            commit,
            preedit: String::new(),
            segments: vec![],
            cursor: 0,
            first_attribute: 0,
            anchor: None,
        }
    }
}

pub(super) struct ChewingTextService {
    thread_mgr: ITfThreadMgr,
    tid: u32,
    input_da_atom: [VARIANT; 2],
    _menu: Menu,
    popup_menu: HMENU,
    lang_icons: LangIconSet,
    lang_bar_buttons: Vec<ITfLangBarItemButton>,
    composition_sink: ITfCompositionSink,

    switch_lang_button: ComObject<LangBarButton>,
    switch_shape_button: ComObject<LangBarButton>,
    ime_mode_button: ComObject<LangBarButton>,

    lang_mode: Cell<TsfLangMode>,
    pending_lang_mode_change: Cell<bool>,
    /// 使用者切換了中英文，還沒有寫入共用的狀態。
    pending_share: Cell<bool>,

    has_focus: bool,
    output_simp_chinese: bool,
    lshift_key_state: ShiftKeyState,
    rshift_key_state: ShiftKeyState,
    cfg: Config,
    keymap: KeymapOp,
    keybindings: Vec<Keybinding>,
    chewing_editor: Editor,
    notification: Option<ComObject<Notification>>,
    candidate_list: Option<ComObject<CandidateList>>,
    composition: Rc<RefCell<Option<ITfComposition>>>,
    pending_edit: Weak<RefCell<Option<CompositionString>>>,

    predictor: Predictor,
    /// 預測的視窗。不放在 `candidate_list`，否則會被當成還在組字而攔下所有按鍵。
    prediction_list: Option<ComObject<CandidateList>>,
    caret: Caret,
    text_edit_sink: ITfTextEditSink,
    /// 前文與預測屬於哪個文件，以及解除註冊用的 cookie。無法註冊時沒有 cookie。
    caret_watch: Option<(ITfContext, Option<u32>)>,
}

/// 單獨按下時不影響文字的按鍵。
fn is_modifier(ksym: Keysym) -> bool {
    matches!(
        ksym,
        SYM_LEFTSHIFT | SYM_RIGHTSHIFT | SYM_LEFTCTRL | SYM_RIGHTCTRL | SYM_LEFTALT | SYM_RIGHTALT
    )
}

impl ChewingTextService {
    pub(super) fn new(
        thread_mgr: ITfThreadMgr,
        tid: u32,
        ts: ComObject<TextService>,
    ) -> Result<ChewingTextService> {
        let da = TF_DISPLAYATTRIBUTE {
            lsStyle: TF_LS_DOT,
            bAttr: TF_ATTR_INPUT,
            ..Default::default()
        };
        let input_da_atom_1 = register_display_attribute(&GUID_INPUT_DISPLAY_ATTRIBUTE_1, da)?;
        let da = TF_DISPLAYATTRIBUTE {
            lsStyle: TF_LS_SOLID,
            bAttr: TF_ATTR_INPUT,
            ..Default::default()
        };
        let input_da_atom_2 = register_display_attribute(&GUID_INPUT_DISPLAY_ATTRIBUTE_2, da)?;

        let g_hinstance = HINSTANCE(G_HINSTANCE.load(Ordering::Relaxed) as *mut c_void);
        let menu = Menu::load(g_hinstance, IDR_MENU);

        CandidateList::window_register_class(g_hinstance);
        Notification::window_register_class(g_hinstance);

        let lang_bar_item_mgr: ITfLangBarItemMgr = thread_mgr.cast()?;
        info!("Detected theme info: {:?}", ThemeDetector::get_theme_info());

        // Create a small factory to reduce repetition when creating the langbar buttons.
        let popup_menu = menu.sub_menu(0);
        let factory = LangBarFactory::new(
            g_hinstance,
            lang_bar_item_mgr.clone(),
            thread_mgr.clone(),
            popup_menu,
        );

        let switch_lang_button = factory.create_button(
            GUID_MODE_BUTTON,
            TF_LBI_STYLE_BTN_BUTTON,
            IDS_SWITCH_LANG,
            IDI_CHI,
            HMENU::default(),
            ID_SWITCH_LANG,
        )?;

        info!("Add language bar buttons to toggle full shape/half shape modes");
        let switch_shape_button = factory.create_button(
            GUID_SHAPE_TYPE_BUTTON,
            TF_LBI_STYLE_BTN_BUTTON,
            IDS_SWITCH_SHAPE,
            IDI_HALF_SHAPE,
            HMENU::default(),
            ID_SWITCH_SHAPE,
        )?;

        info!("Add button for settings and others, may open a popup menu");
        let settings_button = factory.create_button(
            GUID_SETTINGS_BUTTON,
            TF_LBI_STYLE_BTN_MENU,
            IDS_SETTINGS,
            IDI_CONFIG,
            popup_menu,
            0,
        )?;

        // Windows 8 systray IME mode icon
        info!("Add systray IME mode icon to switch Chinese/English modes");
        let ime_mode_button = factory.create_button(
            GUID_LBI_INPUTMODE,
            TF_LBI_STYLE_BTN_BUTTON,
            IDS_SWITCH_LANG,
            IDI_CHI,
            HMENU::default(),
            ID_MODE_ICON,
        )?;

        let lang_bar_buttons = vec![
            switch_lang_button.cast()?,
            switch_shape_button.cast()?,
            settings_button.cast()?,
            ime_mode_button.cast()?,
        ];

        if !in_msix() && should_migrate_user_dir() {
            if let Err(error) = migrate_user_dir() {
                log::error!("Failed to migrate user dir: {}", error.report());
            }
        }

        Config::grant_sandbox_access();

        match Config::has_config_file() {
            Ok(false) => {
                let cfg = Config::from_reg().unwrap_or_else(|error| {
                    error!("unable to load config: {}", error.report());
                    Config::default()
                });
                if let Err(error) = cfg.save_file() {
                    error!("unable to save config: {}", error.report());
                }
            }
            Ok(true) => {}
            Err(error) => {
                error!("unable to check config file: {}", error.report());
            }
        }

        let mut cfg = Config::from_file().unwrap_or_else(|error| {
            error!("unable to load config: {}", error.report());
            Config::default()
        });

        chewing_tip_core::update::check_for_update(&cfg.chewing_tsf, &mut cfg.update_config);

        // Initialize a temp editor, this will be replaced in init_chewing_context.
        let editor = Editor::chewing(None, None)?;

        let mut cts = ChewingTextService {
            thread_mgr,
            tid,
            composition_sink: ts.cast()?,
            input_da_atom: [input_da_atom_1, input_da_atom_2],
            _menu: menu,
            popup_menu,
            lang_icons: LangIconSet::load(),
            lang_mode: Cell::new(TsfLangMode::English),
            has_focus: true,
            output_simp_chinese: Default::default(),
            lshift_key_state: ShiftKeyState::Up,
            rshift_key_state: ShiftKeyState::Up,
            cfg,
            keymap: KeymapOp::None,
            keybindings: vec![],
            chewing_editor: editor,
            lang_bar_buttons,
            switch_lang_button,
            switch_shape_button,
            ime_mode_button,
            notification: Default::default(),
            candidate_list: Default::default(),
            composition: Default::default(),
            pending_edit: Weak::new(),
            pending_lang_mode_change: Cell::new(false),
            pending_share: Cell::new(false),
            predictor: Predictor::default(),
            prediction_list: None,
            caret: Caret::default(),
            text_edit_sink: ts.cast()?,
            caret_watch: None,
        };

        // 必須先初始化中英文模式，init_openclose 才能依預設模式設定初始值
        if let Err(error) = cts.init_chewing_context() {
            error!("unable to initialize chewing: {error:#}");
        }

        if let Err(error) = cts.init_openclose(tid) {
            error!("unable to initialize openclose: {error:#}");
        }

        Ok(cts)
    }

    pub(super) fn deactivate(mut self) -> ITfThreadMgr {
        self.leave_document();
        if let Ok(lang_bar_item_mgr) = self.thread_mgr.cast::<ITfLangBarItemMgr>() {
            for button in self.lang_bar_buttons.drain(0..) {
                if let Err(error) = unsafe { lang_bar_item_mgr.RemoveItem(&button) } {
                    error!("unable to remove lang bar item: {error}");
                }
            }
        }
        // TSF doc: The corresponding ITfTextInputProcessor::Deactivate
        // method that shuts down the text service must release all references
        // to the ptim parameter.
        self.thread_mgr
    }

    pub(super) fn on_kill_focus(&mut self, context: Option<ITfContext>) {
        debug!("on_kill_focus");
        self.has_focus = false;
        self.leave_document();
        if self.is_composing()
            && let Some(context) = context
        {
            if let Some(text) = self.chewing_editor.instant_final_text() {
                // 組字區顯示的是注音，要先換成組好的字
                if let Err(error) =
                    self.set_composition_string(&context, CompositionString::committed(text))
                {
                    error!("failed to commit on focus lost: {error:#}");
                }
                self.chewing_editor.clear();
            }
            self.end_composition(&context);
        }
        self.hide_candidates();
        self.hide_message();
    }

    /// 使用者切換到其他程式。
    ///
    /// 回來時編輯器會重建，而且候選視窗一直開著，所以即時候選要在這時結束組字。
    /// 不一定會另外收到 `on_kill_focus`，兩者都收到時第二次沒有內容可處理。
    pub(super) fn on_kill_thread_focus(&mut self) {
        self.leave_document();
        if self.chewing_editor.instant_view().is_none() {
            return;
        }
        let context = self
            .composition
            .borrow()
            .as_ref()
            .and_then(|composition| unsafe { composition.GetRange().ok()?.GetContext().ok() });
        let has_focus = self.has_focus;
        self.on_kill_focus(context);
        self.has_focus = has_focus;
    }

    pub(super) fn on_focus(&mut self) {
        debug!("on_focus");
        self.has_focus = true;
    }

    pub(super) fn thread_mgr(&self) -> ITfThreadMgr {
        self.thread_mgr.clone()
    }

    /// `shared` 是共用的中英文狀態。讀取時可能重入，要由呼叫端在借用之前讀好。
    pub(super) fn on_thread_focus(&mut self, shared: Option<bool>) -> Result<()> {
        if let Err(error) = self.cfg.reload_if_needed() {
            error!("on_thread_focus: {}", error.report());
        }
        self.apply_runtime_config()?;
        // 使用者可能在其他程式切換過
        if self.shares_lang_mode()
            && let Some(chinese) = shared
        {
            self.lang_mode.update(|mode| mode.with_chinese(chinese));
        }
        self.sync_lang_mode(true)?;
        Ok(())
    }

    fn is_context_mutable(&self, context: &ITfContext) -> Result<bool, TsfError> {
        expect_error("Failed to query ITfContext status", || {
            let status = unsafe { context.GetStatus()? };
            if status.dwDynamicFlags & TF_SD_READONLY != 0 {
                debug!("key not handled - readonly document");
                return Ok(false);
            }
            let compartment_mgr: ITfCompartmentMgr = context.cast()?;
            unsafe {
                let empty_context =
                    compartment_mgr.GetCompartment(&GUID_COMPARTMENT_EMPTYCONTEXT)?;
                let value = i32::try_from(&empty_context.GetValue()?)?;
                if value == 1 {
                    debug!("key not handled - empty context");
                    return Ok(false);
                }

                let disabled =
                    compartment_mgr.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_DISABLED)?;
                let value = i32::try_from(&disabled.GetValue()?)?;
                if value == 1 {
                    debug!("key not handled - keyboard disabled");
                    return Ok(false);
                }
            }
            Ok(true)
        })
    }

    pub(super) fn on_test_keydown(
        &mut self,
        context: &ITfContext,
        ev: SystemKeyboardEvent,
    ) -> Result<bool> {
        let evt = ev.to_keyboard_event(self.keymap);
        if matches!(&self.caret_watch, Some((watched, _)) if watched != context) {
            // 換了文件卻沒有收到通知
            self.leave_document();
        }
        if self.is_predict_key(&evt) && self.is_context_mutable(context)? {
            return Ok(true);
        }
        let handled = self.test_keydown(context, ev)?;
        if handled {
            // 接下來的游標變動是自己造成的
            self.caret = Caret::default();
            self.predictor.begin_key();
            self.close_predictions();
        } else {
            self.key_passed(evt.ksym);
        }
        Ok(handled)
    }

    /// 按鍵交給程式處理，不知道文字會怎麼改變，不再接續先前送出的文字。
    fn key_passed(&mut self, ksym: Keysym) {
        if is_modifier(ksym) {
            self.close_predictions();
        } else {
            self.forget_predictions();
        }
    }

    fn test_keydown(&mut self, context: &ITfContext, ev: SystemKeyboardEvent) -> Result<bool> {
        // NB: self.lang_mode might have changed earlier
        self.chewing_editor
            .set_editor_options(|opt| opt.language_mode = self.lang_mode.get().into());

        let is_context_mutable = self.is_context_mutable(context)?;
        let evt = ev.to_keyboard_event(self.keymap);
        let simulate_english_layout = self.cfg.chewing_tsf.simulate_english_layout != 0;
        // Determine shift key state here, this might be our last chance seeing this key.
        if evt.ksym != SYM_LEFTSHIFT
            && evt.ksym != SYM_RIGHTSHIFT
            && evt.is_state_on(KeyState::Shift)
        {
            self.lshift_key_state = ShiftKeyState::Consumed;
            self.rshift_key_state = ShiftKeyState::Consumed;
        }
        debug!(
            evt:?,
            lshift_key_state:? = self.lshift_key_state,
            rshift_key_state:? = self.rshift_key_state;
            "on_test_keydown"
        );

        let mut shift_down = false;
        if evt.ksym == SYM_LEFTSHIFT
            && (self.cfg.chewing_tsf.switch_lang_with_shift
                || self.cfg.chewing_tsf.switch_lang_with_lshift)
            && matches!(self.lshift_key_state, ShiftKeyState::Up)
        {
            debug!("lshift_key_state = Down");
            self.lshift_key_state = ShiftKeyState::Down(Instant::now());
            shift_down = true;
        }
        if evt.ksym == SYM_RIGHTSHIFT
            && (self.cfg.chewing_tsf.switch_lang_with_shift
                || self.cfg.chewing_tsf.switch_lang_with_rshift)
            && matches!(self.rshift_key_state, ShiftKeyState::Up)
        {
            debug!("rshift_key_state = Down");
            self.rshift_key_state = ShiftKeyState::Down(Instant::now());
            shift_down = true;
        }
        // Step 2. handle any mode change related keydown
        //
        // Ignore all keys if keyboard is closed
        if self.lang_mode.get().is_disabled() {
            return Ok(false);
        }
        //
        // Step 2.1 handle switch lang with Shift
        //
        if shift_down {
            return Ok(false);
        }
        //
        // Step 2.2 handle any keybindings
        //
        if self.keybindings.iter().any(|kb| kb.matches(&evt)) {
            return Ok(true);
        }
        //
        // Step 2.3 ignore CapsLock if disabled
        if evt.ksym == SYM_CAPSLOCK && !self.cfg.chewing_tsf.enable_caps_lock {
            return Ok(false);
        }
        //
        // Step 3. ignore key events if the document is readonly or inactive
        //
        if !is_context_mutable {
            return Ok(false);
        }
        //
        // Step 4. ignore key events if they might be shortcut keys
        //
        if evt.is_state_on(KeyState::Alt) {
            // bypass IME. This might be a shortcut key used in the application
            debug!("key not handled - Alt modifier key was down");
            return Ok(false);
        }
        if evt.is_state_on(KeyState::Control) {
            if is_edit_key(&self.chewing_editor, &evt) {
                return Ok(true);
            }
            // bypass IME. This might be a shortcut key used in the application
            if self.is_composing() && evt.ksym.is_digit() {
                // need to handle userphrase
                return Ok(true);
            } else if evt.is_state_on(KeyState::Shift)
                && self.cfg.chewing_tsf.easy_symbols_with_shift_ctrl
            {
                // need to handle easy symbol input
                return Ok(true);
            } else {
                debug!("key not handled - Ctrl modifier key was down");
                return Ok(false);
            }
        }
        if self.cfg.chewing_tsf.enable_caps_lock
            && !self.cfg.chewing_tsf.lock_chinese_on_caps_lock
            && evt.ksym.is_unicode()
        {
            // need to handle case conversion
            return Ok(true);
        }
        if !self.is_composing() {
            let shape_mode = self.chewing_editor.editor_options().character_form;
            // don't do further handling in pure English + half shape mode
            if self.lang_mode.get() == LanguageMode::English
                && shape_mode == CharacterForm::Halfwidth
                && !simulate_english_layout
                && self.cfg.chewing_tsf.auto_commit_symbols
            {
                if evt.ksym == SYM_SPACE
                    && evt.is_state_on(KeyState::Shift)
                    && self.cfg.chewing_tsf.enable_fullwidth_toggle_key
                {
                    // need to handle fullwidth mode switch
                    return Ok(true);
                } else {
                    debug!("key not handled - in English mode");
                    return Ok(false);
                }
            }
            // No need to handle VK_SPACE when not composing and not fullshape mode
            // This make the space key available for other shortcuts
            if evt.ksym == SYM_SPACE
                && shape_mode != CharacterForm::Fullwidth
                && !evt.is_state_on(KeyState::Shift)
                && self.cfg.chewing_tsf.auto_commit_symbols
            {
                return Ok(false);
            }
            if !evt.ksym.is_unicode() {
                debug!("key not handled - key is not printable");
                return Ok(false);
            }
        }
        Ok(true)
    }

    pub(super) fn on_keydown(
        &mut self,
        context: &ITfContext,
        ev: SystemKeyboardEvent,
    ) -> Result<bool> {
        if !self.on_test_keydown(context, ev)? {
            return Ok(false);
        }
        let evt = ev.to_keyboard_event(self.keymap);
        if self.is_predict_key(&evt) {
            self.press_predict_key(context, &evt)?;
            return Ok(true);
        }
        let handled = self.keydown(context, ev)?;
        if !handled {
            self.key_passed(evt.ksym);
        } else if !self.predictor.continues(self.is_composing()) {
            self.forget_predictions();
        }
        Ok(handled)
    }

    fn keydown(&mut self, context: &ITfContext, ev: SystemKeyboardEvent) -> Result<bool> {
        let mut evt = ev.to_keyboard_event(self.keymap);
        debug!(evt:?; "on_keydown");

        // Handle keybindings
        // FIXME: refactor this
        let mut text_action = None;
        if let Some(keybinding) = self.keybindings.iter().find(|kb| kb.matches(&evt)) {
            debug!("matched keybinding on action={}", keybinding.action);
            let mut handled = true;
            match keybinding.action.as_str() {
                "toggle_simplified_chinese" => {
                    self.toggle_simp_chinese()?;
                }
                "text" => {
                    if !self.chewing_editor.is_empty()
                        || self.chewing_editor.instant_final_text().is_some()
                    {
                        self.chewing_editor.commit()?;
                    }
                    text_action = Some(keybinding.param.clone());
                    handled = false;
                }
                act => {
                    if act.starts_with("selecting_") {
                        handled = false;
                    } else {
                        error!("Unsupported keybinding action: {act}");
                    }
                }
            }
            if handled {
                // FIXME: refactor this so candidate list is always updated before return
                if let Err(error) = self.update_candidates(context) {
                    error!("{}", error.report());
                }
                return Ok(true);
            }
        }

        if text_action.is_some() {
            // do nothing, handled later
        } else if evt.ksym.is_unicode() {
            let mut momentary_english_mode = false;
            let upper_case = if matches!(self.lang_mode.get(), TsfLangMode::Chinese) {
                // If shift is pressed, but we don't want to enter full shape symbols,
                // or easy_symbol_input is not enabled.
                if evt.is_state_on(KeyState::Shift)
                    && (!self.cfg.chewing_tsf.full_shape_symbols || evt.ksym.is_atoz())
                    && !self.cfg.chewing_tsf.easy_symbols_with_shift
                    && !(evt.is_state_on(KeyState::Control)
                        && self.cfg.chewing_tsf.easy_symbols_with_shift_ctrl)
                {
                    momentary_english_mode = !keeps_shift_letter(&self.chewing_editor, &evt);
                    if self.cfg.chewing_tsf.upper_case_with_shift {
                        evt.is_state_on(KeyState::Shift)
                    } else {
                        !evt.is_state_on(KeyState::Shift)
                    }
                } else {
                    evt.is_state_on(KeyState::Shift)
                }
            } else {
                if self.cfg.chewing_tsf.enable_caps_lock {
                    evt.is_state_on(KeyState::Shift)
                } else {
                    evt.is_state_on(KeyState::Shift) ^ evt.is_state_on(KeyState::CapsLock)
                }
            };
            evt.ksym = if evt.ksym.is_ascii() {
                let code = evt.ksym.to_unicode();
                if upper_case {
                    Keysym::from(code.to_ascii_uppercase())
                } else {
                    Keysym::from(code.to_ascii_lowercase())
                }
            } else {
                evt.ksym
            };
            // HACK: convert sel_keys key to number key
            if self.chewing_editor.is_selecting() {
                evt = self.map_sel_key(evt);
            }
            if evt.ksym == SYM_SPACE && evt.is_state_on(KeyState::Shift) {
                // TODO: maybe this can be merged back to the default branch?
                self.chewing_editor.process_keyevent(evt);
            } else if self.lang_mode.get() == LanguageMode::English || momentary_english_mode {
                let old_lang_mode = self.chewing_editor.editor_options().language_mode;
                self.chewing_editor
                    .set_editor_options(|opt| opt.language_mode = LanguageMode::English);
                self.chewing_editor.process_keyevent(evt);
                self.chewing_editor
                    .set_editor_options(|opt| opt.language_mode = old_lang_mode);
            } else {
                self.chewing_editor.process_keyevent(evt);
            }
        } else {
            let mut key_handled = false;
            // 即時候選的反白由編輯器管理，方向鍵與 Enter 直接交給它
            let instant =
                self.chewing_editor.instant_view().is_some() && !self.chewing_editor.is_selecting();
            if self.cfg.chewing_tsf.cursor_cand_list
                && !instant
                && let Some(candidate_list) = &self.candidate_list
            {
                match candidate_list.filter_key_event(evt.ksym) {
                    FilterKeyResult::HandledCommit => {
                        let sel_key = candidate_list.current_sel();
                        self.chewing_editor.select(sel_key)?;
                        key_handled = true;
                    }
                    FilterKeyResult::Handled => {
                        candidate_list.show();
                        return Ok(true);
                    }
                    FilterKeyResult::NotHandled => {
                        // do nothing
                    }
                }
                if let Some(keybinding) = self.keybindings.iter().find(|kb| kb.matches(&evt)) {
                    debug!("matched keybinding on action={}", keybinding.action);
                    match keybinding.action.as_str() {
                        "selecting_unlearn_phrase" => {
                            if self.chewing_editor.is_selecting() {
                                if self.cfg.chewing_tsf.cursor_cand_list
                                    && let Some(candidate_list) = &self.candidate_list
                                {
                                    let phrase = candidate_list.current_phrase();
                                    let phrase_len = phrase.chars().count();
                                    // TODO: expose begin and end from selector
                                    let cursor = if self.cfg.chewing_tsf.phrase_choice_rearward {
                                        self.chewing_editor.cursor().saturating_sub(phrase_len - 1)
                                    } else {
                                        self.chewing_editor.cursor()
                                    };
                                    let syllables: Vec<Syllable> = self
                                        .chewing_editor
                                        .symbols()
                                        .iter()
                                        .skip(cursor)
                                        .take(phrase_len)
                                        .map_while(|s| s.to_syllable())
                                        .collect();
                                    if syllables.len() == phrase_len {
                                        if let Err(error) =
                                            self.chewing_editor.unlearn_phrase(&syllables, &phrase)
                                        {
                                            error!("failed to unlearn phrase: {error}");
                                        }
                                        if let Err(error) = self.update_candidates(context) {
                                            error!("{}", error.report());
                                        }
                                        // TODO: move this to editor
                                        self.show_message(
                                            context,
                                            &format!("刪除：{phrase}").into(),
                                            Duration::from_millis(500),
                                        )?;
                                        key_handled = true;
                                    }
                                }
                            }
                        }
                        act => {
                            error!("Unsupported keybinding action: {act}");
                        }
                    }
                }
            }

            if !key_handled {
                self.chewing_editor.process_keyevent(evt);
            }
        }

        let last_behavior = self.chewing_editor.last_key_behavior();
        let has_text_action = text_action.is_some();

        // Handle UI display before early return
        if let Err(error) = self.update_candidates(context) {
            error!("{}", error.report());
        }
        if !self.chewing_editor.notification().is_empty() {
            let msg = HSTRING::from(self.chewing_editor.notification());
            self.show_message(context, &msg, Duration::from_millis(500))?;
        }
        debug!("updated candidates and notifications");

        if last_behavior == EditorKeyBehavior::Ignore {
            debug!("early return - chewing ignored key");
            return Ok(false);
        }

        if last_behavior == EditorKeyBehavior::Bell {
            if self.cfg.chewing_tsf.beep_on_error {
                let _ = unsafe { MessageBeep(MB_ICONWARNING) };
            }
        }

        // Not composing so we can commit the text immediately
        if !self.is_composing()
            && (last_behavior == EditorKeyBehavior::Commit || text_action.is_some())
        {
            let text = self.chewing_editor.display_commit().to_owned();
            self.chewing_editor.ack();
            debug!(text; "commit string");
            self.insert_text(context, &text)?;
            if let Some(param) = text_action {
                self.insert_text(context, &param)?;
            }
            self.text_sent(context, &text, has_text_action);
            debug!("commit string ok");
            return Ok(true);
        }

        let commit = if last_behavior == EditorKeyBehavior::Commit {
            let mut commit = self.chewing_editor.display_commit().to_owned();
            self.chewing_editor.ack();
            if let Some(param) = text_action {
                commit.push_str(&param);
            }
            commit
        } else {
            String::new()
        };

        self.update_preedit(context, commit.clone())?;
        if !commit.is_empty() {
            self.text_sent(context, &commit, has_text_action);
        }

        Ok(true)
    }

    /// 送出文字之後更新預測。`text` 是轉換成簡體之前的文字，寫入的要求必須已經提出。
    fn text_sent(&mut self, context: &ITfContext, text: &str, has_text_action: bool) {
        if !self.cfg.chewing_tsf.predict_next {
            self.leave_document();
            return;
        }
        if has_text_action {
            self.forget_predictions();
            return;
        }
        self.predictor.remember(text);
        self.refresh_predictions(context);
    }

    /// 看得到預測，而且這個鍵用來操作預測。
    fn is_predict_key(&self, evt: &KeyboardEvent) -> bool {
        let visible = self.prediction_list.as_ref();
        // 程式可能已經自行關閉輸入法
        self.lang_mode.get() == LanguageMode::Chinese
            && visible.is_some_and(|list| list.is_visible())
            && self.predictor.handles(evt)
    }

    fn press_predict_key(&mut self, context: &ITfContext, evt: &KeyboardEvent) -> Result<()> {
        let per_row = self.chewing_editor.editor_options().candidates_per_row;
        match self.predictor.press(evt, per_row) {
            PredictKey::Redraw => {
                self.draw_predictions();
                if let Some(list) = &self.prediction_list {
                    list.show();
                    list.resize();
                }
            }
            PredictKey::Accept(text) => {
                self.caret = Caret::default();
                if self.output_simp_chinese {
                    self.insert_text(context, &zhconv(&text, Variant::ZhHans))?;
                } else {
                    self.insert_text(context, &text)?;
                }
                self.text_sent(context, &text, false);
            }
            PredictKey::Close | PredictKey::Pass => self.close_predictions(),
        }
        Ok(())
    }

    /// 依送出的文字列出預測。失敗時只是沒有預測，不影響已經送出的文字。
    fn refresh_predictions(&mut self, context: &ITfContext) {
        let editor = &self.chewing_editor;
        let idle = editor.instant_view().is_some()
            && !editor.is_selecting()
            && editor.is_empty()
            && !editor.entering_syllable();
        let items = if idle && self.lang_mode.get() == LanguageMode::Chinese {
            editor.predict_next(self.predictor.context(), MAX_PREDICTIONS)
        } else {
            vec![]
        };
        if items.is_empty() {
            self.close_predictions();
        } else {
            self.predictor.show(items);
            if self.prediction_list.is_none() {
                let window = unsafe { context.GetActiveView().and_then(|view| view.GetWnd()) };
                // UILess console may not have valid HWND
                let hwnd = window.unwrap_or_default();
                match CandidateList::new(hwnd, self.thread_mgr.clone()) {
                    Ok(list) => {
                        // 知道位置之後才顯示
                        list.hide();
                        self.prediction_list = Some(list);
                    }
                    Err(error) => {
                        error!("unable to show predictions: {error:#}");
                        self.predictor.close();
                    }
                }
            }
            self.draw_predictions();
        }
        if self.predictor.context().is_empty() {
            return;
        }
        self.watch_caret(context);
        self.caret = Caret::default();
        let fallback = match &self.prediction_list {
            Some(_) => self.get_selection_rect(context).unwrap_or_default(),
            None => RECT::default(),
        };
        let session = FollowCaret::new(
            context.clone(),
            self.caret.clone(),
            self.prediction_list.clone(),
            fallback,
        )
        .into_object();
        request_edit_session(
            context,
            self.tid,
            session.as_interface(),
            TF_ES_ASYNC | TF_ES_READ,
        );
    }

    fn draw_predictions(&self) {
        let Some(list) = &self.prediction_list else {
            return;
        };
        let items = self.predictor.items().iter();
        let items = if self.output_simp_chinese {
            items.map(|text| zhconv(text, Variant::ZhHans)).collect()
        } else {
            items.cloned().collect()
        };
        let selected = self.predictor.selected();
        list.set_model(Model {
            items,
            use_cursor: selected.is_some(),
            current_sel: selected.unwrap_or_default(),
            ..styled_model(&self.cfg.chewing_tsf)
        });
    }

    /// 關閉預測，之後送出的文字仍然接續先前的文字。
    fn close_predictions(&mut self) {
        self.predictor.close();
        if let Some(list) = self.prediction_list.take() {
            list.hide();
            list.end_ui_element();
        }
    }

    /// 關閉預測，而且不再接續先前送出的文字。
    pub(super) fn forget_predictions(&mut self) {
        self.predictor.forget();
        self.caret = Caret::default();
        self.close_predictions();
    }

    /// 離開送出文字的文件。
    pub(super) fn leave_document(&mut self) {
        self.forget_predictions();
        self.unwatch_caret();
    }

    /// 送出文字之後應該在的游標位置。
    pub(super) fn watched_caret(&self) -> Option<ITfRange> {
        self.caret.try_borrow().ok()?.clone()
    }

    fn watch_caret(&mut self, context: &ITfContext) {
        if matches!(&self.caret_watch, Some((watched, _)) if watched == context) {
            return;
        }
        self.unwatch_caret();
        let cookie = context.cast::<ITfSource>().and_then(|source| unsafe {
            source.AdviseSink(&ITfTextEditSink::IID, &self.text_edit_sink)
        });
        if let Err(error) = &cookie {
            debug!("unable to watch the caret: {error}");
        }
        self.caret_watch = Some((context.clone(), cookie.ok()));
    }

    fn unwatch_caret(&mut self) {
        if let Some((context, Some(cookie))) = self.caret_watch.take()
            && let Err(error) = context
                .cast::<ITfSource>()
                .and_then(|source| unsafe { source.UnadviseSink(cookie) })
        {
            debug!("unable to stop watching the caret: {error}");
        }
    }

    pub(super) fn on_test_keyup(
        &mut self,
        context: &ITfContext,
        ev: SystemKeyboardEvent,
    ) -> Result<bool> {
        if self.lang_mode.get().is_disabled() {
            return Ok(false);
        }
        self.on_keyup(context, ev)
    }

    pub(super) fn on_keyup(
        &mut self,
        context: &ITfContext,
        ev: SystemKeyboardEvent,
    ) -> Result<bool> {
        let evt = ev.to_keyboard_event(self.keymap);

        let last_is_lshift = evt.ksym == SYM_LEFTSHIFT
            && self.lshift_key_state.release().is_some_and(|duration| {
                duration < Duration::from_millis(self.cfg.chewing_tsf.shift_key_sensitivity as u64)
            });
        let last_is_rshift = evt.ksym == SYM_RIGHTSHIFT
            && self.rshift_key_state.release().is_some_and(|duration| {
                duration < Duration::from_millis(self.cfg.chewing_tsf.shift_key_sensitivity as u64)
            });
        let switch_with_lshift = self.cfg.chewing_tsf.switch_lang_with_shift
            || self.cfg.chewing_tsf.switch_lang_with_lshift;
        let switch_with_rshift = self.cfg.chewing_tsf.switch_lang_with_shift
            || self.cfg.chewing_tsf.switch_lang_with_rshift;

        let last_is_capslock = evt.ksym == SYM_CAPSLOCK;

        debug!(last_is_lshift, last_is_rshift, last_is_capslock; "");

        if (last_is_lshift && switch_with_lshift) || (last_is_rshift && switch_with_rshift) {
            // TODO: simplify this
            if self.cfg.chewing_tsf.enable_caps_lock {
                // Locked by CapsLock
                let msg = match self.lang_mode.get() {
                    TsfLangMode::English => HSTRING::from("CapsLock 鎖定英數模式"),
                    TsfLangMode::Chinese => HSTRING::from("CapsLock 鎖定中文模式"),
                    _ => HSTRING::from("輸入法關閉中"), // unreachable
                };
                if self.cfg.chewing_tsf.show_notification {
                    self.show_message(context, &msg, Duration::from_millis(500))?;
                }
            } else {
                self.toggle_lang_mode()?;
                let msg = match self.lang_mode.get() {
                    TsfLangMode::English => HSTRING::from("英數模式"),
                    TsfLangMode::Chinese => HSTRING::from("中文模式"),
                    _ => HSTRING::from("輸入法關閉中"), // unreachable
                };
                if self.cfg.chewing_tsf.show_notification {
                    self.show_message(context, &msg, Duration::from_millis(500))?;
                }
            }
        }

        if self.cfg.chewing_tsf.enable_caps_lock && last_is_capslock {
            self.sync_lang_mode(true)?;
            let msg = match self.lang_mode.get() {
                TsfLangMode::English => HSTRING::from("英數模式"),
                TsfLangMode::Chinese => HSTRING::from("中文模式"),
                _ => HSTRING::from("輸入法關閉中"), // unreachable
            };
            if self.cfg.chewing_tsf.show_notification {
                self.show_message(context, &msg, Duration::from_millis(500))?;
            }
        }

        // It is usually harmless to bubble up the keyup event but can be problematic if
        // keyup of a corresponding keydown doesn't match. Shortcut might be stuck, and
        // key repeat might not stop. So we always return `false` and handle keyup in
        // `on_test_keyup`.
        Ok(false)
    }

    fn toggle_keyboard_openclose(&self) {
        self.lang_mode.update(|mode| match mode {
            TsfLangMode::Chinese => TsfLangMode::DisabledChinese,
            TsfLangMode::English => TsfLangMode::DisabledEnglish,
            TsfLangMode::DisabledChinese => TsfLangMode::Chinese,
            TsfLangMode::DisabledEnglish => TsfLangMode::English,
        });
    }

    pub(super) fn on_composition_terminated(
        &mut self,
        ecwrite: u32,
        composition: &ITfComposition,
    ) -> Result<()> {
        if self.chewing_editor.instant_view().is_some() {
            let replaced = self.replace_interrupted(ecwrite, composition);
            // 不論能否寫入都要清理，否則候選視窗會留著，下次打字也會重複送出
            self.on_composition_terminated_tail()?;
            return replaced;
        }
        unsafe {
            let composition_range = composition
                .GetRange()
                .inspect_err(|_| debug!("failed to get composition range"))?;
            let doc_mgr = self
                .thread_mgr
                .GetFocus()
                .context("failed to get current ITfDocumentMgr")?;
            let context = doc_mgr
                .GetTop()
                .context("failed to get current ITfContext")?;

            // When a composition is interrupted by the application we only need to
            // clear the display attributes. When I tested this, clearing the display attribute
            // is not necessary, but this is what mozc was doing.
            //
            // In pure TSF mode, the composition string is automatically committed on termination.
            // In TSF/IMM32 bridge mode, the bridge sets a default property which we override to
            // have the same commit on unselect behavior. See [`TextService_Impl::Activate`].
            let disp_attr_prop =
                context.GetProperty(&windows::Win32::UI::TextServices::GUID_PROP_ATTRIBUTE)?;
            disp_attr_prop
                .Clear(ecwrite, &composition_range)
                .inspect_err(|_| debug!("failed to clear display attribute"))?;
        }
        self.on_composition_terminated_tail()
    }

    /// 即時候選的組字區是注音，被中斷時換成組好的字並清除底線。
    fn replace_interrupted(&self, ecwrite: u32, composition: &ITfComposition) -> Result<()> {
        unsafe {
            let range = composition.GetRange()?;
            if let Some(text) = interrupted_text(&self.chewing_editor, self.output_simp_chinese)
                && let Err(error) = range.SetText(ecwrite, 0, &HSTRING::from(text))
            {
                // 這個程式不允許寫入，只能保留注音
                error!(
                    "unable to replace the interrupted composition: {:?}",
                    error.code()
                );
            }
            // 焦點可能已經移到其他文件，要用組字區本身所在的文件
            let property = range
                .GetContext()
                .and_then(|context| context.GetProperty(&GUID_PROP_ATTRIBUTE));
            if let Err(error) = property.and_then(|it| it.Clear(ecwrite, &range)) {
                debug!("failed to clear display attribute: {:?}", error.code());
            }
        }
        Ok(())
    }

    /// 在其他編輯工作階段中被中斷，事後才處理。此時沒有寫入權限，無法取代注音。
    pub(super) fn on_composition_terminated_deferred(&mut self) -> Result<()> {
        if self.chewing_editor.instant_final_text().is_some() {
            error!("composition was interrupted inside an edit session, zhuyin is left as is");
        }
        self.on_composition_terminated_tail()
    }

    // SAFETY: this method must not cause TSF callback reentrant
    pub(super) fn on_composition_terminated_tail(&mut self) -> Result<()> {
        debug!(has_focus=self.has_focus; "on_composition_terminated_tail");
        self.forget_predictions();
        if self.candidate_list.is_some() {
            self.hide_candidates();
        }
        let editor = &mut self.chewing_editor;
        if editor.is_selecting() {
            let _ = editor.cancel_selecting();
        }
        editor.clear_syllable_editor();
        editor.clear_composition_editor();
        if let Some(cell) = self.pending_edit.upgrade() {
            debug!("Clear pending edits to avoid double commits");
            cell.replace(None);
        }
        self.pending_edit = Weak::new();
        self.composition.replace(None);
        Ok(())
    }

    pub(super) fn on_compartment_change_ro(&self, guid: &GUID) -> Result<()> {
        debug!(has_focus=self.has_focus; "on_compartment_change_ro");
        if guid != &GUID_COMPARTMENT_KEYBOARD_OPENCLOSE {
            return Ok(());
        }
        // 同步模式下不能用 pending_lang_mode_change 判斷這次通知是不是自己觸發的：
        // 啟用（例如從日文切換過來）時 init_chewing_context 會把旗標設為 true，
        // 但 init_openclose 寫入 compartment 時事件接收器還沒註冊，旗標不會被清掉，
        // 導致第一次 Ctrl+Space 被當成自己觸發而忽略，之後要按三次才會切到中文。
        // 這裡一律依 compartment 的值決定模式，本身就具冪等性，自己觸發的通知也不會改變結果，
        // 所以只清掉旗標，不再拿它當條件。
        self.pending_lang_mode_change.set(false);
        if self.has_focus {
            // 啟用「同步中英文模式與輸入法開關」時，Ctrl+Space 的行為比照微軟注音：
            // 只在中文與英文之間切換，不會進入「關閉」狀態。
            // 直接依 compartment 的值決定模式（1 = 中文、0 = 英文），重複通知也不會翻回去。
            let compartment_mgr: ITfCompartmentMgr = self.thread_mgr.cast()?;
            let value = unsafe {
                compartment_mgr
                    .GetCompartment(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE)?
                    .GetValue()?
            };
            let is_open = i32::try_from(&value).map(|v| v != 0).unwrap_or(true);
            self.lang_mode.set(if is_open {
                TsfLangMode::Chinese
            } else {
                TsfLangMode::English
            });
            // 程式自行開關輸入法時不影響其他程式
            if shared_mode::is_toggle_key_down() {
                self.pending_share.set(true);
            }
            self.sync_lang_mode(false)?;
        }
        Ok(())
    }

    pub(super) fn on_compartment_change(&mut self, guid: &GUID) -> Result<()> {
        debug!(has_focus=self.has_focus; "on_compartment_change");
        if guid == &GUID_COMPARTMENT_KEYBOARD_OPENCLOSE
            && !self.pending_lang_mode_change.take()
            && self.has_focus
        {
            // Compartment change is caused by Ctrl+Space shortcut, starting
            // a sync_lang_mode cycle.
            self.toggle_keyboard_openclose();
            self.sync_lang_mode(false)?;
            if self.is_composing() && self.lang_mode.get().is_disabled() {
                self.chewing_editor.commit()?;
                if self.chewing_editor.instant_view().is_some() {
                    self.hide_candidates();
                }
                let commit = self.chewing_editor.display_commit().to_owned();
                self.chewing_editor.ack();
                debug!(commit; "commit string");
                unsafe {
                    let doc_mgr = self
                        .thread_mgr
                        .GetFocus()
                        .context("failed to get current ITfDocumentMgr")?;
                    let context = doc_mgr
                        .GetTop()
                        .context("failed to get current ITfContext")?;
                    self.set_composition_string(&context, CompositionString::committed(commit))?;
                    self.end_composition(&context);
                }
                debug!("commit string ok");
            }
        }
        Ok(())
    }

    pub(super) fn on_command(&mut self, id: u32, cmd_type: CommandType) {
        self.forget_predictions();
        if matches!(cmd_type, CommandType::RightClick) {
            if id == ID_MODE_ICON {
                let mut pos = POINT::default();
                let ret = unsafe {
                    let _ = GetCursorPos(&mut pos);
                    TrackPopupMenu(
                        self.popup_menu,
                        TPM_NONOTIFY
                            | TPM_RETURNCMD
                            | TPM_LEFTALIGN
                            | TPM_BOTTOMALIGN
                            | TPM_LEFTBUTTON,
                        pos.x,
                        pos.y,
                        None,
                        GetFocus(),
                        None,
                    )
                };
                if ret.as_bool() {
                    self.on_command(ret.0 as u32, CommandType::Menu);
                } else {
                    let last_error = unsafe { GetLastError() };
                    let hresult = last_error.to_hresult();
                    error!("unable to open popup menu: {}", hresult.message());
                }
            }
        } else {
            match id {
                ID_SWITCH_LANG => {
                    if let Err(error) = self.toggle_lang_mode() {
                        error!("unable to toggle lang mode: {error}");
                    }
                }
                ID_SWITCH_SHAPE => {
                    if let Err(error) = self.toggle_shape_mode() {
                        error!("unable to toggle shape mode: {error}");
                    }
                }
                ID_MODE_ICON => {
                    if let Err(error) = self.toggle_lang_mode() {
                        error!("unable to toggle lang mode: {error}");
                    }
                }
                ID_HASHED => open_url("chewing-editor://open"),
                ID_CONFIG => open_url("chewing-preferences://config"),
                ID_OUTPUT_SIMP_CHINESE => {
                    if let Err(error) = self.toggle_simp_chinese() {
                        error!("unable to toggle simplified chinese: {error}");
                    }
                }
                ID_CHECK_NEW_VER => open_url(&self.cfg.update_config.current_update_info_url),
                ID_ABOUT => open_url("chewing-preferences://about"),
                ID_WEBSITE => open_url("https://chewing.im/"),
                ID_GROUP => open_url("https://groups.google.com/group/chewing-devel"),
                ID_BUGREPORT => open_url("https://codeberg.org/chewing/windows-chewing-tsf/issues"),
                ID_DICT_BUGREPORT => {
                    open_url("https://codeberg.org/chewing/libchewing-data/issues")
                }
                ID_MOEDICT => open_url("https://www.moedict.tw/"),
                ID_DICT => open_url("https://dict.revised.moe.edu.tw/"),
                ID_SIMPDICT => open_url("https://dict.concised.moe.edu.tw/"),
                ID_LITTLEDICT => open_url("https://dict.mini.moe.edu.tw/"),
                ID_PROVERBDICT => open_url("https://dict.idioms.moe.edu.tw/"),
                ID_CHEWING_HELP => open_url("https://chewing.im/features.html"),
                _ => {}
            }
        }
    }

    fn update_preedit(&mut self, context: &ITfContext, commit: String) -> Result<()> {
        let mut shown = render_preedit(&self.chewing_editor);
        if self.chewing_editor.instant_view().is_some()
            && !self.chewing_editor.is_selecting()
            && let Some(candidate_list) = &self.candidate_list
        {
            // 對齊未確認注音的開頭，打字時視窗才不會跟著游標移動
            let start = match shown.segments[..] {
                [_, (start, _)] => start,
                _ => 0,
            };
            shown.anchor = Some((start, candidate_list.clone()));
        }

        // has something in composition buffer
        if !shown.preedit.is_empty() {
            self.set_composition_string(context, CompositionString { commit, ..shown })?;
        } else {
            // nothing left in composition buffer, terminate composition status
            if self.is_composing() {
                self.set_composition_string(context, CompositionString::committed(commit))?;
            }
            // We also need to make sure that the candidate window is not
            // currently shown. When typing symbols with ` key, it's possible
            // that the composition string empty, while the candidate window is
            // shown. We should not terminate the composition in this case.
            if self.candidate_list.is_none() {
                self.end_composition(context);
            }
        }
        Ok(())
    }

    fn insert_text(&self, context: &ITfContext, text: &str) -> Result<()> {
        debug!(text; "going to request immediate text insertion");
        let htext = text.into();
        let session = InsertText::new(context.clone(), htext).into_object();
        request_edit_session(
            context,
            self.tid,
            session.as_interface(),
            TF_ES_ASYNC | TF_ES_READWRITE,
        );
        Ok(())
    }

    fn end_composition(&mut self, context: &ITfContext) {
        // Transfer the ownership of this composition to the EndComposition edit session.
        let composition = mem::replace(&mut self.composition, Rc::new(RefCell::new(None)));
        self.pending_edit = Weak::new();
        let session = EndComposition::new(context.clone(), composition).into_object();
        request_edit_session(
            context,
            self.tid,
            session.as_interface(),
            TF_ES_ASYNC | TF_ES_READWRITE,
        );
    }

    fn set_composition_string(
        &mut self,
        context: &ITfContext,
        mut text: CompositionString,
    ) -> Result<()> {
        debug!(commit = text.commit, preedit = text.preedit; "set composition string");
        if self.output_simp_chinese {
            text.commit = zhconv(&text.commit, Variant::ZhHans);
            text.preedit = zhconv(&text.preedit, Variant::ZhHans);
        }
        if let Some(cell) = self.pending_edit.upgrade() {
            debug!(cursor = text.cursor, preedit = text.preedit; "Reuse existing edit session");
            cell.replace(Some(text));
        } else {
            let pending = Rc::new(RefCell::new(Some(text)));
            let session = SetCompositionString::new(
                context.clone(),
                self.composition.clone(),
                self.composition_sink.clone(),
                self.input_da_atom.clone(),
                pending.clone(),
            )
            .into_object();
            self.pending_edit = Rc::downgrade(&pending);
            request_edit_session(
                context,
                self.tid,
                session.as_interface(),
                TF_ES_ASYNC | TF_ES_READWRITE,
            );
        }
        Ok(())
    }

    fn get_selection_rect(&self, context: &ITfContext) -> Result<RECT> {
        let session = SelectionRect::new(context.clone()).into_object();
        request_edit_session(
            context,
            self.tid,
            session.as_interface(),
            TF_ES_SYNC | TF_ES_READ,
        );
        Ok(session.rect())
    }

    fn show_message(
        &mut self,
        context: &ITfContext,
        text: &HSTRING,
        dur: Duration,
    ) -> Result<(), scoped_error::Error> {
        expect_error("Failed to show message", || {
            let hwnd = unsafe {
                let view = context.GetActiveView()?;
                // UILess console may not have valid HWND
                view.GetWnd().unwrap_or_default()
            };
            let notification = Notification::new(hwnd, self.thread_mgr.clone())?;
            let colors = current_palette(&self.cfg.chewing_tsf);
            notification.set_model(NotificationModel {
                text: text.clone(),
                font_family: HSTRING::from(&self.cfg.chewing_tsf.font_family),
                font_size: self.cfg.chewing_tsf.font_size as f32,
                fg_color: color_s(&colors.notify_fg),
                bg_color: color_s(&colors.notify_bg),
                border_color: color_s(&colors.notify_border),
            });
            if let Ok(rect) = self.get_selection_rect(context) {
                notification.set_position(rect.left + 50, rect.bottom + 50);
                // HACK set position again to use correct DPI setting
                notification.set_position(rect.left + 50, rect.bottom + 50);
            }
            notification.show();
            notification.set_timer(dur);
            self.notification = Some(notification);
            Ok(())
        })
    }

    fn hide_message(&mut self) {
        if let Some(notification) = self.notification.take() {
            notification.set_timer(Duration::ZERO);
            notification.end_ui_element();
        }
    }

    fn update_candidates(&mut self, context: &ITfContext) -> Result<(), scoped_error::Error> {
        expect_error("Failed to refresh candidate window", || {
            let instant = self
                .chewing_editor
                .instant_view()
                .filter(|view| !view.items.is_empty());
            if !self.chewing_editor.is_selecting() && instant.is_none() {
                self.hide_candidates();
                return Ok(());
            }
            let is_new = self.candidate_list.is_none();
            if is_new {
                let view = unsafe { context.GetActiveView()? };
                // UILess console may not have valid HWND
                let hwnd = unsafe { view.GetWnd().unwrap_or_default() };
                let candidate_list = CandidateList::new(hwnd, self.thread_mgr.clone())?;
                self.candidate_list = Some(candidate_list);
            }

            if let (Some(view), Some(candidate_list)) = (instant, &self.candidate_list) {
                let cfg = &self.cfg.chewing_tsf;
                let items = if self.output_simp_chinese {
                    let items = view.items.iter();
                    items.map(|text| zhconv(text, Variant::ZhHans)).collect()
                } else {
                    view.items
                };
                candidate_list.set_model(Model {
                    items,
                    has_sentence: view.has_sentence,
                    total_page: view.total_pages as u32,
                    current_page: view.page as u32 + 1,
                    use_cursor: true,
                    current_sel: view.highlighted,
                    ..styled_model(cfg)
                });
                candidate_list.show();
                // 之後由寫入組字區的工作階段移到注音的開頭
                if is_new && let Ok(rect) = self.get_selection_rect(context) {
                    candidate_list.follow(rect);
                } else {
                    candidate_list.resize();
                }
                return Ok(());
            }

            let editor = &self.chewing_editor;
            if let Some(candidate_list) = &self.candidate_list {
                let cfg = &self.cfg.chewing_tsf;
                let sel_keys = SEL_KEYS[cfg.sel_key_type as usize];
                let n = editor.editor_options().candidates_per_page;
                let total_page = editor.total_page()? as u32;
                let current_page = editor.current_page_no()? as u32 + 1;
                let mut items = editor.paginated_candidates()?;
                if total_page == 0 {
                    // TODO: handle this properly in chewing-rs
                    self.chewing_editor.cancel_selecting()?;
                    self.hide_candidates();
                    return Ok(());
                }
                items.truncate(n);
                candidate_list.set_model(Model {
                    items,
                    show_selkeys: true,
                    selkeys: sel_keys.chars().take(n).map(|k| k as u16).collect(),
                    total_page,
                    current_page,
                    use_cursor: cfg.cursor_cand_list,
                    ..styled_model(cfg)
                });

                candidate_list.show();

                if let Ok(rect) = self.get_selection_rect(context) {
                    candidate_list.set_position(rect.left, rect.bottom);
                    // HACK set position again to use correct DPI setting
                    candidate_list.set_position(rect.left, rect.bottom);
                }
            }

            Ok(())
        })
    }

    fn hide_candidates(&mut self) {
        if let Some(candidate_list) = self.candidate_list.take() {
            candidate_list.hide();
            candidate_list.end_ui_element();
        }
    }

    fn toggle_simp_chinese(&mut self) -> Result<()> {
        self.output_simp_chinese = !self.output_simp_chinese;
        debug!(
            "toggle output simplified chinese: {}",
            self.output_simp_chinese
        );
        let check_flag = if self.output_simp_chinese {
            MF_CHECKED
        } else {
            MF_UNCHECKED
        };
        unsafe {
            CheckMenuItem(self.popup_menu, ID_OUTPUT_SIMP_CHINESE, check_flag.0);
        }
        self.update_lang_buttons()?;
        Ok(())
    }

    fn toggle_shape_mode(&mut self) -> Result<()> {
        self.chewing_editor.set_editor_options(|opt| {
            opt.character_form = match opt.character_form {
                CharacterForm::Fullwidth => CharacterForm::Halfwidth,
                CharacterForm::Halfwidth => CharacterForm::Fullwidth,
            }
        });
        let check_flag = match self.chewing_editor.editor_options().character_form {
            CharacterForm::Fullwidth => MF_CHECKED,
            CharacterForm::Halfwidth => MF_UNCHECKED,
        };
        unsafe {
            CheckMenuItem(self.popup_menu, ID_SWITCH_SHAPE, check_flag.0);
        }
        self.update_lang_buttons()?;

        Ok(())
    }

    fn sync_lang_mode(&self, internal: bool) -> Result<()> {
        debug!("set pending_lang_mode_change to {internal}");
        self.pending_lang_mode_change.set(internal);
        if !self.lang_mode.get().is_disabled() {
            let cfg = &self.cfg.chewing_tsf;
            let evt = SystemKeyboardEvent::default().to_keyboard_event(self.keymap);
            if cfg.enable_caps_lock {
                let (locked_mode, unlocked_mode) = if cfg.lock_chinese_on_caps_lock {
                    (TsfLangMode::Chinese, TsfLangMode::English)
                } else {
                    (TsfLangMode::English, TsfLangMode::Chinese)
                };
                if evt.is_state_on(KeyState::CapsLock) {
                    self.lang_mode.set(locked_mode);
                } else {
                    self.lang_mode.set(unlocked_mode);
                }
            }
        }
        debug!("new lang_mode={:?}", self.lang_mode.get());
        self.update_lang_buttons()?;

        Ok(())
    }

    /// 是否與其他程式共用中英文狀態。由 Caps Lock 決定模式時不需要共用。
    fn shares_lang_mode(&self) -> bool {
        self.cfg.chewing_tsf.share_lang_mode && !self.cfg.chewing_tsf.enable_caps_lock
    }

    fn shared_lang_mode(&self) -> Option<bool> {
        self.shares_lang_mode()
            .then(|| shared_mode::load(&self.thread_mgr, &SHARED_LANG_MODE))
            .flatten()
    }

    pub(crate) fn should_sync_keyboard_openclose(&self) -> bool {
        self.cfg.chewing_tsf.sync_lang_mode_openclose
    }

    fn init_openclose(&self, tid: u32) -> Result<()> {
        let compartment_mgr: ITfCompartmentMgr = self.thread_mgr.cast()?;
        unsafe {
            let compartment =
                compartment_mgr.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE)?;
            let _ = compartment.GetValue()?;
            // 同步模式下，初始值必須與目前的中英文模式一致（預設英文時為 0），
            // 否則第一次按 Ctrl+Space 會因為值沒有變化而看起來沒有反應。
            let initial: i32 = if self.cfg.chewing_tsf.sync_lang_mode_openclose
                && matches!(self.lang_mode.get(), TsfLangMode::English)
            {
                0
            } else {
                1
            };
            let _ = compartment.SetValue(tid, &initial.into());
        }
        Ok(())
    }

    fn toggle_lang_mode(&mut self) -> Result<()> {
        self.forget_predictions();
        let prev = self.lang_mode.get();
        self.lang_mode.update(|v| match v {
            TsfLangMode::English => TsfLangMode::Chinese,
            TsfLangMode::Chinese => TsfLangMode::English,
            TsfLangMode::DisabledEnglish => TsfLangMode::DisabledChinese,
            TsfLangMode::DisabledChinese => TsfLangMode::DisabledEnglish,
        });
        self.pending_share.set(true);
        self.sync_lang_mode(true)?;

        if prev != self.lang_mode.get() {
            unsafe {
                let doc_mgr = self
                    .thread_mgr
                    .GetFocus()
                    .context("failed to get current ITfDocumentMgr")?;
                let context = doc_mgr
                    .GetTop()
                    .context("failed to get current ITfContext")?;
                if self.chewing_editor.instant_view().is_some() {
                    self.chewing_editor.finish_entering_syllable();
                    if let Err(error) = self.update_candidates(&context) {
                        error!("{}", error.report());
                    }
                } else {
                    self.chewing_editor.clear_syllable_editor();
                }
                self.update_preedit(&context, String::new())?;
            }
        }

        Ok(())
    }

    fn get_lang_icon(&self) -> HICON {
        let icons = match (self.lang_mode.get(), self.output_simp_chinese) {
            (TsfLangMode::Chinese, true) => self.lang_icons.sc,
            (TsfLangMode::Chinese, false) => self.lang_icons.tc,
            _ => self.lang_icons.en,
        };
        info!(
            "current_update_info_url: {}",
            self.cfg.update_config.current_update_info_url
        );
        let show_dot = !self.cfg.update_config.current_update_info_url.is_empty();
        match (ThemeDetector::detect_theme(), show_dot) {
            (WindowsTheme::Light | WindowsTheme::Unknown, true) => icons.light_dot,
            (WindowsTheme::Light | WindowsTheme::Unknown, false) => icons.light,
            (WindowsTheme::Dark, true) => icons.dark_dot,
            (WindowsTheme::Dark, false) => icons.dark,
        }
    }

    fn is_composing(&self) -> bool {
        // when candidate window is shown we are composing even without a composition
        self.composition.borrow().is_some() || self.candidate_list.is_some()
    }

    fn init_chewing_context(&mut self) -> Result<()> {
        self.apply_init_config()?;
        self.sync_lang_mode(true)?;
        Ok(())
    }

    fn build_editor_from_cfg(cfg: &ChewingTsfConfig) -> Result<Editor> {
        // Recreate editor to load latest user files
        let mut editor = Editor::chewing(None, None)?;
        editor.set_editor_options(|opt| {
            opt.easy_symbol_input = cfg.easy_symbols_with_shift || cfg.easy_symbols_with_shift_ctrl;
            // NB: Historically the config was inverted
            opt.user_phrase_add_dir = if cfg.add_phrase_forward {
                UserPhraseAddDirection::Backward
            } else {
                UserPhraseAddDirection::Forward
            };
            opt.phrase_choice_rearward = cfg.phrase_choice_rearward;
            opt.auto_shift_cursor = cfg.advance_after_selection;
            opt.auto_wrap_cursor = cfg.auto_wrap_cursor;
            opt.keep_invalid_zhuyin = cfg.keep_invalid_zhuyin;
            opt.instant_candidates = cfg.instant_candidates;
            apply_layout_options(opt, cfg);
            opt.esc_clear_all_buffer = cfg.esc_clean_all_buf;
            opt.space_is_select_key = cfg.show_cand_with_space_key;
            opt.cycle_first_n_selects = cfg.cycle_first_n_selects.max(0) as usize;
            opt.disable_auto_learn_phrase = !cfg.enable_auto_learn;
            opt.auto_learn_user_history = cfg.auto_learn_user_history;
            opt.auto_learn_new_words = cfg.auto_learn_new_words;
            opt.auto_commit_threshold = cfg.auto_commit_threshold;
            opt.auto_commit_symbols = cfg.auto_commit_symbols;
            opt.enable_fullwidth_toggle_key = cfg.enable_fullwidth_toggle_key;
            opt.sort_candidates_by_frequency = cfg.sort_candidates_by_frequency;
        });
        let kbtype = KeyboardLayoutCompat::try_from(cfg.keyboard_layout as u8)
            .unwrap_or(KeyboardLayoutCompat::Default);
        set_keyboard(&mut editor, cfg, kbtype);
        Ok(editor)
    }

    /// Initializes the config to the user default
    fn apply_init_config(&mut self) -> Result<()> {
        let cfg = &self.cfg.chewing_tsf;
        self.output_simp_chinese = cfg.output_simp_chinese;
        let check_flag = if self.output_simp_chinese {
            MF_CHECKED
        } else {
            MF_UNCHECKED
        };
        unsafe {
            CheckMenuItem(self.popup_menu, ID_OUTPUT_SIMP_CHINESE, check_flag.0);
        }
        self.lang_mode.set(TsfLangMode::initial(
            self.shared_lang_mode(),
            self.cfg.chewing_tsf.default_english,
        ));
        self.apply_runtime_config()?;
        self.chewing_editor.set_editor_options(|opt| {
            if self.cfg.chewing_tsf.default_full_space {
                opt.character_form = CharacterForm::Fullwidth;
            }
        });
        Ok(())
    }

    /// Applys config changes that should be effective at runtime
    fn apply_runtime_config(&mut self) -> Result<()> {
        let cfg = &self.cfg.chewing_tsf;
        let kbtype = KeyboardLayoutCompat::try_from(cfg.keyboard_layout as u8)
            .unwrap_or(KeyboardLayoutCompat::Default);
        self.keymap = keymap_from_kbtype(kbtype);
        if cfg.simulate_english_layout != 0 {
            let sim = SimulatedKeyboard::from(cfg.simulate_english_layout);
            self.keymap = sim.into();
        }
        self.chewing_editor = Self::build_editor_from_cfg(cfg)?;
        self.forget_predictions();
        let cfg = &self.cfg.chewing_tsf;
        let _ = self.update_lang_buttons();
        let keybindings = cfg
            .keybind
            .iter()
            .filter_map(|kb| Keybinding::try_from(kb).ok())
            .collect();
        self.keybindings = keybindings;
        Ok(())
    }

    fn update_lang_buttons(&self) -> Result<()> {
        let icon = self.get_lang_icon();
        self.switch_lang_button.set_icon(icon)?;
        self.ime_mode_button.set_icon(icon)?;
        let _ = self
            .ime_mode_button
            .set_enabled(!self.lang_mode.get().is_disabled());
        // TODO extract shape mode change to dedicated method
        let shape_mode = self.chewing_editor.editor_options().character_form;
        let icon = if shape_mode == CharacterForm::Fullwidth {
            self.lang_icons.full_shape
        } else {
            self.lang_icons.half_shape
        };
        self.switch_shape_button.set_icon(icon)?;

        unsafe {
            CheckMenuItem(
                self.popup_menu,
                ID_SWITCH_SHAPE,
                if shape_mode == CharacterForm::Fullwidth {
                    MF_CHECKED.0
                } else {
                    MF_UNCHECKED.0
                },
            );
        }
        unsafe {
            let _ = EnableMenuItem(
                self.popup_menu,
                ID_CHECK_NEW_VER,
                match self.cfg.update_config.current_update_info_url.as_str() {
                    "" => MF_GRAYED,
                    _ => MF_ENABLED,
                },
            );
        }
        Ok(())
    }

    fn map_sel_key(&self, mut evt: KeyboardEvent) -> KeyboardEvent {
        if let Some(idx) = SEL_KEYS[self.cfg.chewing_tsf.sel_key_type as usize]
            .chars()
            .position(|it| it == evt.ksym.to_unicode())
        {
            match idx {
                0..9 => {
                    evt.code = Keycode(keycode::KEY_1.0 + idx as u8);
                    evt.ksym = Keysym(keysym::SYM_1.0 + idx as u32);
                }
                _ => {
                    evt.code = keycode::KEY_0;
                    evt.ksym = keysym::SYM_0;
                }
            }
        };
        evt
    }
}

/// Reentrant prone operations can only be done via this type to ensure
/// we don't hold mutable borrow while performing reentrant operations.
pub(crate) struct ReentrantOps<'a> {
    tip: Ref<'a, Option<ChewingTextService>>,
}

impl<'a> ReentrantOps<'a> {
    pub(crate) fn from_ref(
        cell: &'a RefCell<Option<ChewingTextService>>,
        tip_ref: Ref<'a, Option<ChewingTextService>>,
    ) -> ReentrantOps<'a> {
        let _ = cell;
        ReentrantOps { tip: tip_ref }
    }
    pub(crate) fn from_mut(
        cell: &'a RefCell<Option<ChewingTextService>>,
        tip_mut: RefMut<'_, Option<ChewingTextService>>,
    ) -> ReentrantOps<'a> {
        // Drop the only mutabble reference so we can create an immutable one
        drop(tip_mut);
        ReentrantOps { tip: cell.borrow() }
    }

    pub(crate) fn sync_keyboard_openclose(&self, force: bool) -> Result<()> {
        let Some(tip) = self.tip.as_ref() else {
            bail!("chewing_tip is not initialized");
        };
        debug!(force, pending_lang_mode_change=tip.pending_lang_mode_change.get(); "sync_keyboard_openclose");
        if tip.pending_share.take() && tip.shares_lang_mode() {
            let chinese = tip.lang_mode.get().is_chinese();
            if let Err(error) =
                shared_mode::store(&tip.thread_mgr, tip.tid, &SHARED_LANG_MODE, chinese)
            {
                debug!("unable to share lang mode: {error:#}");
            }
        }
        if !force && !tip.pending_lang_mode_change.get() {
            return Ok(());
        }
        if !tip.cfg.chewing_tsf.sync_lang_mode_openclose {
            // sync openclose is disabled by default
            tip.pending_lang_mode_change.set(false);
            return Ok(());
        }
        let compartment_mgr: ITfCompartmentMgr = tip.thread_mgr.cast()?;
        unsafe {
            let compartment =
                compartment_mgr.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE)?;
            let openclose: i32 = match tip.lang_mode.get() {
                TsfLangMode::Chinese => 1,
                TsfLangMode::English => 0,
                _ => 0,
            };
            // NB: recursively call this inside compartment callback will fail
            let _ = compartment.SetValue(tip.tid, &openclose.into());
        }

        Ok(())
    }
}

/// 目前應該使用的配色。每次顯示時重新讀取，Windows 的顏色改變後才會跟著變。
fn current_palette(cfg: &ChewingTsfConfig) -> Palette {
    let system = if cfg.follow_system_colors {
        SystemColors::read()
    } else {
        SystemColors::default()
    };
    palette(cfg, &system)
}

/// 依設定的字型、配色與欄數建立空白的候選內容。
fn styled_model(cfg: &ChewingTsfConfig) -> Model {
    let colors = current_palette(cfg);
    Model {
        cand_per_row: cfg.cand_per_row as u32,
        font_family: HSTRING::from(&cfg.font_family),
        font_size: cfg.font_size as f32,
        fg_color: color_s(&colors.fg),
        bg_color: color_s(&colors.bg),
        highlight_fg_color: color_s(&colors.highlight_fg),
        highlight_bg_color: color_s(&colors.highlight_bg),
        border_color: color_s(&colors.border),
        selkey_color: color_s(&colors.selkey),
        highlight_selkey_color: color_s(&colors.highlight_selkey),
        ..Default::default()
    }
}

/// 更換鍵盤，並改用對應的轉換引擎。
fn set_keyboard(editor: &mut Editor, cfg: &ChewingTsfConfig, kbtype: KeyboardLayoutCompat) {
    let syl = syl_editor_from_kbtype(kbtype);
    let engine = engine_kind(cfg, syl.supports_toneless());
    editor.set_syllable_editor(syl);
    editor.set_editor_options(|opt| opt.conversion_engine = engine);
}

/// 鍵盤對應的音節編輯器。
///
/// 讀取設定時已經排除不支援即時候選的鍵盤，其餘都是換了英文排列的標準鍵盤。
pub(super) fn syl_editor_from_kbtype(kbtype: KeyboardLayoutCompat) -> Box<dyn SyllableEditor> {
    use zhuyin_layout::*;
    match kbtype {
        KeyboardLayoutCompat::Ibm => Box::new(Ibm::new()),
        KeyboardLayoutCompat::GinYieh => Box::new(GinYieh::new()),
        KeyboardLayoutCompat::Et => Box::new(Et::new()),
        _ => Box::new(Standard::new()),
    }
}

fn keymap_from_kbtype(kbtype: KeyboardLayoutCompat) -> KeymapOp {
    match kbtype {
        KeyboardLayoutCompat::Dvorak => KeymapOp::Ksym(&INVERTED_DVORAK_MAP),
        KeyboardLayoutCompat::Carpalx => KeymapOp::Ksym(&INVERTED_QGMLWY_MAP),
        KeyboardLayoutCompat::ColemakDhAnsi => KeymapOp::Ksym(&INVERTED_COLEMAK_DH_ANSI_MAP),
        KeyboardLayoutCompat::ColemakDhOrth => KeymapOp::Ksym(&INVERTED_COLEMAK_DH_ORTH_MAP),
        KeyboardLayoutCompat::Workman => KeymapOp::Ksym(&INVERTED_WORKMAN_MAP),
        KeyboardLayoutCompat::Colemak => KeymapOp::Ksym(&INVERTED_COLEMAK_MAP),
        _ => KeymapOp::None,
    }
}

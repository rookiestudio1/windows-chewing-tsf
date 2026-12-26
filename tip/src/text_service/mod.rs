// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (c) 2026 Kan-Ru Chen

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    ptr::null_mut,
};

use log::{debug, error};
use scoped_error::{ErrorExt, expect_error, impl_context_error};
use windows::Win32::{
    Foundation::{E_UNEXPECTED, FALSE, LPARAM, WPARAM},
    UI::TextServices::*,
};
use windows_core::{
    BOOL, BSTR, ComObjectInterface, GUID, IUnknown, IUnknown_Vtbl, Interface, InterfaceRef, Ref,
    Result, implement, interface,
};

use crate::{
    quirk::{FpGuard, Quirk},
    text_service::chewing::ReentrantOps,
    w32::imm32::{ImeDpi, patch_ime_info, release_ime_info},
};

use self::chewing::ChewingTextService;
use self::display_attribute::{EnumTfDisplayAttributeInfo, get_display_attribute_info};
use self::edit_session::caret_moved;
use self::key_event::SystemKeyboardEvent;
use self::shared_mode::SHARED_LANG_MODE;

mod chewing;
mod display_attribute;
mod edit_session;
mod icons;
mod key_event;
mod lang_bar;
mod menu;
mod predictor;
mod preedit;
mod resources;
mod shared_mode;
mod theme;
mod ui_elements;

impl_context_error!(TipError);

const CHEWING_TSF_CLSID: GUID = GUID::from_u128(0x13F2EF08_575C_4D8C_88E0_F67BB8052B84);
const GUID_INPUT_DISPLAY_ATTRIBUTE_1: GUID = GUID::from_u128(0xEEA32958_DC57_4542_9FC833C74F5CAAA9);
const GUID_INPUT_DISPLAY_ATTRIBUTE_2: GUID =
    GUID::from_u128(0x211F1E9E_8C3F_437A_B25E_C83F627468DB);

#[derive(Debug, Copy, Clone)]
#[repr(C)]
pub(super) enum CommandType {
    LeftClick,
    RightClick,
    Menu,
}

#[interface("f320f835-b95d-4d3f-89d5-fd4ab7b9d7bb")]
pub(super) unsafe trait IFnRunCommand: IUnknown {
    fn on_command(&self, id: u32, cmd_type: CommandType);
}

/// 可能在其他回呼處理到一半時收到，而且不能略過的通知。
enum Deferred {
    Activate(ITfThreadMgr, u32),
    Deactivate,
    /// 目前與先前取得焦點的文件。
    SetFocus(Option<ITfDocumentMgr>, Option<ITfDocumentMgr>),
    SetThreadFocus,
    KillThreadFocus,
    OpencloseChanged,
    /// 送出文字之後，使用者把游標移到別處。
    CaretMoved,
}

/// 離開回呼時處理期間累積的通知。必須在借用狀態之前建立，才會在歸還之後執行。
struct TailGuard<'a>(&'a TextService_Impl);

impl Drop for TailGuard<'_> {
    fn drop(&mut self) {
        self.0.tail_handler();
    }
}

#[implement(
    IFnRunCommand,
    ITfCompartmentEventSink,
    ITfCompositionSink,
    ITfDisplayAttributeProvider,
    ITfFunctionProvider,
    ITfKeyEventSink,
    ITfTextEditSink,
    ITfTextInputProcessorEx,
    ITfThreadMgrEventSink,
    ITfThreadFocusSink
)]
pub(super) struct TextService {
    /// 借用期間呼叫 TSF 或 Win32 都可能派送視窗訊息，再回頭呼叫這裡的其他回呼。
    /// 回呼不能 unwind，借用失敗時 panic 會讓整個程式中止，所以除了 [`Deferred`]
    /// 的處理以外，一律使用 `try_borrow`。
    inner: RefCell<Option<ChewingTextService>>,
    tid: Cell<u32>,
    thread_cookies: RefCell<Vec<u32>>,
    keyboard_openclose_cookie: Cell<u32>,
    key_busy: Cell<bool>,
    composition_terminated: Cell<bool>,
    pimedpi: Cell<*mut ImeDpi>,
    /// 狀態被借用時收到的通知，由外層的 [`TailGuard`] 依序處理。
    deferred: RefCell<VecDeque<Deferred>>,
}

impl TextService {
    pub(super) fn new() -> TextService {
        TextService {
            inner: RefCell::default(),
            tid: Cell::default(),
            thread_cookies: RefCell::new(vec![]),
            keyboard_openclose_cookie: Cell::new(TF_INVALID_COOKIE),
            key_busy: Cell::new(false),
            composition_terminated: Cell::new(false),
            pimedpi: Cell::new(null_mut()),
            deferred: RefCell::default(),
        }
    }
}

impl TextService_Impl {
    /// 立即處理通知；狀態正被外層借用時，留到外層結束後處理。
    fn handle_or_defer(&self, event: Deferred) {
        self.deferred.borrow_mut().push_back(event);
        self.tail_handler();
    }

    fn tail_handler(&self) {
        loop {
            {
                let Ok(mut borrowed_ts) = self.inner.try_borrow_mut() else {
                    debug!("text service is busy, leaving deferred events to the outer handler");
                    return;
                };
                if self.composition_terminated.take()
                    && let Some(ts) = borrowed_ts.as_mut()
                    && let Err(error) = ts.on_composition_terminated_deferred()
                {
                    error!("failed to handle on_composition_terminated_tail: {error}");
                }
            }
            // 處理時會再收到通知，不能握著佇列
            let event = self.deferred.borrow_mut().pop_front();
            match event {
                Some(event) => self.handle(event),
                None if self.composition_terminated.get() => {}
                None => return,
            }
        }
    }

    /// 只能由 [`Self::tail_handler`] 在確認狀態沒有被借用後呼叫。
    fn handle(&self, event: Deferred) {
        match event {
            Deferred::Activate(thread_mgr, tid) => self.activate(&thread_mgr, tid),
            Deferred::Deactivate => self.deactivate(),
            Deferred::SetFocus(focus, prev_focus) => self.set_focus(focus, prev_focus),
            Deferred::SetThreadFocus => self.set_thread_focus(),
            Deferred::KillThreadFocus => {
                if let Some(ts) = self.inner.borrow_mut().as_mut() {
                    ts.on_kill_thread_focus();
                }
            }
            Deferred::CaretMoved => {
                if let Some(ts) = self.inner.borrow_mut().as_mut() {
                    ts.forget_predictions();
                }
            }
            Deferred::OpencloseChanged => {
                // 沒有同步開關狀態時，處理途中的變更是自己造成的，不需要理會
                if self.syncs_openclose()
                    && let Err(error) =
                        self.sync_compartment_change(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE)
                {
                    error!("Unable to handle compartment change: {error:#}");
                }
            }
        }
    }

    fn activate(&self, thread_mgr: &ITfThreadMgr, tid: u32) {
        let res = expect_error::<(), TipError>("Failed to activate chewing_tip", || {
            debug!(tid; "tip::activate");

            if matches!(
                Quirk::query(),
                None | Some(Quirk {
                    skip_imm32_patch: false
                })
            ) {
                debug!("trying to override the default IMM32 property set by MSCTF.dll");
                let pimedpi = match patch_ime_info() {
                    Ok(p) => p,
                    Err(error) => {
                        error!("{:?}", error);
                        null_mut()
                    }
                };
                self.pimedpi.set(pimedpi);
            }

            self.tid.set(tid);
            let mut ts = self.inner.borrow_mut();
            let mut thread_cookies = self.thread_cookies.borrow_mut();
            let composition_sink: InterfaceRef<ITfCompositionSink> = self.as_interface_ref();
            let cts =
                ChewingTextService::new(thread_mgr.clone(), tid, composition_sink.cast_object()?)?;
            ts.replace(cts);

            let punk: InterfaceRef<IUnknown> = self.as_interface_ref();
            // Set up event sinks
            unsafe {
                let source: ITfSource = thread_mgr.cast()?;
                thread_cookies
                    .push(source.AdviseSink(&ITfThreadMgrEventSink::IID, self.as_interface_ref())?);
                thread_cookies
                    .push(source.AdviseSink(&ITfThreadFocusSink::IID, self.as_interface_ref())?);
                let source_single: ITfSourceSingle = thread_mgr.cast()?;
                if let Err(error) =
                    source_single.AdviseSingleSink(tid, &ITfFunctionProvider::IID, punk)
                {
                    error!("Unable to register function provider: {error:#}");
                }
                let keystroke_mgr: ITfKeystrokeMgr = thread_mgr.cast()?;
                if let Err(error) =
                    keystroke_mgr.AdviseKeyEventSink(tid, self.as_interface_ref(), true)
                {
                    error!("Unable to register key event sink: {error:#}");
                }
                let compartment_mgr: ITfCompartmentMgr = thread_mgr.cast()?;
                let openclose_compartment =
                    compartment_mgr.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE)?;
                let source: ITfSource = openclose_compartment.cast()?;
                self.keyboard_openclose_cookie.set(
                    source.AdviseSink(&ITfCompartmentEventSink::IID, self.as_interface_ref())?,
                );
            }
            Ok(())
        });

        // Log error - never return failure from this method because the
        // TSF manager might not be able to initialize again.
        if let Err(error) = res {
            error!("{}", error.report());
        }
    }

    fn deactivate(&self) {
        let res = expect_error::<(), TipError>("Failed to deactivate chewing_tip", || {
            debug!("tip::deactivate");
            if !self.pimedpi.get().is_null() {
                debug!("releasing previously acquired PIMEDPI pointer");
                if let Err(error) = release_ime_info(self.pimedpi.get()) {
                    error!("{:?}", error);
                }
                self.pimedpi.set(null_mut());
            }
            let thread_cookies = self.thread_cookies.take();

            if let Some(ts) = self.inner.borrow_mut().take() {
                let thread_mgr = ts.deactivate();

                // Remove event sinks
                unsafe {
                    let source: ITfSource = thread_mgr.cast()?;
                    for cookie in thread_cookies {
                        source.UnadviseSink(cookie)?;
                    }
                    let source_single: ITfSourceSingle = thread_mgr.cast()?;
                    source_single.UnadviseSingleSink(self.tid.get(), &ITfFunctionProvider::IID)?;
                    let keystroke_mgr: ITfKeystrokeMgr = thread_mgr.cast()?;
                    keystroke_mgr.UnadviseKeyEventSink(self.tid.get())?;
                    let compartment_mgr: ITfCompartmentMgr = thread_mgr.cast()?;
                    let openclose_compartment =
                        compartment_mgr.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE)?;
                    let source: ITfSource = openclose_compartment.cast()?;
                    source.UnadviseSink(self.keyboard_openclose_cookie.get())?;
                }
            }
            Ok(())
        });
        if let Err(error) = res {
            error!("{}", error.report());
        }
    }

    fn set_focus(&self, focus: Option<ITfDocumentMgr>, prev_focus: Option<ITfDocumentMgr>) {
        let changed = focus != prev_focus;
        // 先取得文件內容再借用，呼叫應用程式時可能重入
        let prev_context = prev_focus.and_then(|doc_mgr| unsafe { doc_mgr.GetTop().ok() });
        let mut borrowed_ts = self.inner.borrow_mut();
        let Some(ts) = borrowed_ts.as_mut() else {
            return;
        };
        if changed {
            ts.forget_predictions();
        }
        if focus.is_none() {
            ts.on_kill_focus(prev_context);
        } else {
            ts.on_focus();
        }
    }

    fn set_thread_focus(&self) {
        let thread_mgr = self.inner.borrow().as_ref().map(|ts| ts.thread_mgr());
        let Some(thread_mgr) = thread_mgr else {
            return;
        };
        // 讀取全域 compartment 時會派送視窗訊息，經常因此收到 OnSetFocus，不能在借用時讀取
        let shared = shared_mode::load(&thread_mgr, &SHARED_LANG_MODE);
        let mut borrowed_ts = self.inner.borrow_mut();
        let Some(ts) = borrowed_ts.as_mut() else {
            return;
        };
        if let Err(error) = ts.on_thread_focus(shared) {
            error!("Unable to handle focus: {error:#}");
            return;
        }
        let reentrant_ops = ReentrantOps::from_mut(&self.inner, borrowed_ts);
        if let Err(error) = reentrant_ops.sync_keyboard_openclose(false) {
            error!("Unable to sync lang mode: {error:#}");
        }
    }

    fn syncs_openclose(&self) -> bool {
        self.inner.try_borrow().is_ok_and(|ts| {
            ts.as_ref()
                .is_some_and(|ts| ts.should_sync_keyboard_openclose())
        })
    }

    /// 同步開關狀態時，依 compartment 的值更新中英文模式。
    fn sync_compartment_change(&self, guid: &GUID) -> anyhow::Result<()> {
        let borrowed_ts = self.inner.try_borrow()?;
        let Some(ts) = borrowed_ts.as_ref() else {
            return Ok(());
        };
        ts.on_compartment_change_ro(guid)?;
        if guid == &GUID_COMPARTMENT_KEYBOARD_OPENCLOSE {
            ReentrantOps::from_ref(&self.inner, borrowed_ts).sync_keyboard_openclose(true)?;
        }
        Ok(())
    }
}

// XXX MS document says "The TSF manager obtains an instance of this
// interface by calling CoCreateInstance with the class identifier
// passed to ITfCategoryMgr::RegisterCategory with GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER
// and IID_ITfDisplayAttributeProvider. For more information, see
// Providing Display Attributes." However, in practice the DisplayAttributeMgr
// directly queries the text service object for the interface, so we need
// to handle the query interface here.
impl ITfDisplayAttributeProvider_Impl for TextService_Impl {
    fn EnumDisplayAttributeInfo(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        Ok(EnumTfDisplayAttributeInfo::default().into())
    }

    fn GetDisplayAttributeInfo(&self, guid: *const GUID) -> Result<ITfDisplayAttributeInfo> {
        get_display_attribute_info(guid)
    }
}

impl ITfFunctionProvider_Impl for TextService_Impl {
    fn GetType(&self) -> Result<GUID> {
        Ok(GUID::zeroed())
    }

    fn GetDescription(&self) -> Result<BSTR> {
        Ok(BSTR::from("Chewing TSF Function Provider"))
    }

    fn GetFunction(&self, _rguid: *const GUID, riid: *const GUID) -> Result<IUnknown> {
        if !riid.is_null() && unsafe { *riid } == IFnRunCommand::IID {
            let punk: InterfaceRef<IUnknown> = self.as_interface_ref();
            return Ok(punk.to_owned());
        }
        Err(TS_E_NOINTERFACE.into())
    }
}

impl IFnRunCommand_Impl for TextService_Impl {
    unsafe fn on_command(&self, id: u32, cmd_type: CommandType) {
        let _tail = TailGuard(self);
        let Ok(mut borrowed_ts) = self.inner.try_borrow_mut() else {
            debug!("text service is busy, ignoring command {id}");
            return;
        };
        let Some(ts) = borrowed_ts.as_mut() else {
            return;
        };
        ts.on_command(id, cmd_type);
        let reentrant_ops = ReentrantOps::from_mut(&self.inner, borrowed_ts);
        if let Err(error) = reentrant_ops.sync_keyboard_openclose(false) {
            error!("Unable to sync lang mode: {error:#}");
        }
    }
}

impl ITfTextInputProcessor_Impl for TextService_Impl {
    fn Activate(&self, ptim: Ref<ITfThreadMgr>, tid: u32) -> Result<()> {
        let _fp = FpGuard::enter();
        // Log error - never return failure from this method because the
        // TSF manager might not be able to initialize again.
        match ptim.ok() {
            Ok(thread_mgr) => self.handle_or_defer(Deferred::Activate(thread_mgr.clone(), tid)),
            Err(error) => error!("Failed to activate chewing_tip: {error:#}"),
        }
        Ok(())
    }

    fn Deactivate(&self) -> Result<()> {
        let _fp = FpGuard::enter();
        self.handle_or_defer(Deferred::Deactivate);
        Ok(())
    }
}

impl ITfTextInputProcessorEx_Impl for TextService_Impl {
    fn ActivateEx(&self, ptim: Ref<ITfThreadMgr>, tid: u32, _dwflags: u32) -> Result<()> {
        self.Activate(ptim, tid)
    }
}

impl ITfThreadMgrEventSink_Impl for TextService_Impl {
    fn OnInitDocumentMgr(&self, _pdim: Ref<ITfDocumentMgr>) -> Result<()> {
        debug!("OnInitDocumentMgr");
        Ok(())
    }

    fn OnUninitDocumentMgr(&self, _pdim: Ref<ITfDocumentMgr>) -> Result<()> {
        debug!("OnUninitDocumentMgr");
        Ok(())
    }

    fn OnSetFocus(
        &self,
        pdimfocus: Ref<ITfDocumentMgr>,
        pdimprevfocus: Ref<ITfDocumentMgr>,
    ) -> Result<()> {
        let _fp = FpGuard::enter();
        debug!(
            focus:? = pdimfocus.as_ref(),
            prevfocus:? = pdimprevfocus.as_ref(); "on_set_focus"
        );
        // Excel switches document upon first key down. Skip this superflos
        // focus change.
        if self.key_busy.get() {
            return Ok(());
        }
        self.handle_or_defer(Deferred::SetFocus(
            pdimfocus.cloned(),
            pdimprevfocus.cloned(),
        ));
        Ok(())
    }

    fn OnPushContext(&self, _pic: Ref<ITfContext>) -> Result<()> {
        Ok(())
    }

    fn OnPopContext(&self, _pic: Ref<ITfContext>) -> Result<()> {
        Ok(())
    }
}

impl ITfThreadFocusSink_Impl for TextService_Impl {
    fn OnSetThreadFocus(&self) -> Result<()> {
        let _fp = FpGuard::enter();
        debug!("on_set_thread_focus");
        self.handle_or_defer(Deferred::SetThreadFocus);
        Ok(())
    }
    fn OnKillThreadFocus(&self) -> Result<()> {
        let _fp = FpGuard::enter();
        debug!("on_kill_thread_focus");
        self.handle_or_defer(Deferred::KillThreadFocus);
        Ok(())
    }
}

impl ITfKeyEventSink_Impl for TextService_Impl {
    fn OnSetFocus(&self, foreground: BOOL) -> Result<()> {
        debug!(foreground:?; "ITfKeyEventSink::OnSetFocus");
        Ok(())
    }

    fn OnTestKeyDown(&self, pic: Ref<ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        let _fp = FpGuard::enter();
        let _tail = TailGuard(self);
        debug!(wparam:?, lparam:?; "on_test_keydown");
        let should_handle = {
            let Ok(mut borrowed_ts) = self.inner.try_borrow_mut() else {
                debug!("text service is busy, leaving the key to the program");
                return Ok(FALSE);
            };
            let Some(ts) = borrowed_ts.as_mut() else {
                return Ok(FALSE);
            };
            let ev = SystemKeyboardEvent::new(wparam.0 as u16, lparam.0);
            match ts.on_test_keydown(pic.ok()?, ev) {
                Ok(v) => v,
                Err(error) => {
                    error!("Unable to handle OnTestKeyDown: {error:#}");
                    return Err(E_UNEXPECTED.into());
                }
            }
        };
        Ok(should_handle.into())
    }

    fn OnTestKeyUp(&self, pic: Ref<ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        let _fp = FpGuard::enter();
        let _tail = TailGuard(self);
        debug!(wparam:?, lparam:?; "on_test_keyup");
        let should_handle = {
            let Ok(mut borrowed_ts) = self.inner.try_borrow_mut() else {
                debug!("text service is busy, leaving the key to the program");
                return Ok(FALSE);
            };
            let Some(ts) = borrowed_ts.as_mut() else {
                return Ok(FALSE);
            };
            let ev = SystemKeyboardEvent::new(wparam.0 as u16, lparam.0);
            let should_handle = match ts.on_test_keyup(pic.ok()?, ev) {
                Ok(v) => v,
                Err(error) => {
                    error!("Unable to handle OnTestKeyUp: {error:#}");
                    return Err(E_UNEXPECTED.into());
                }
            };
            let reentrant_ops = ReentrantOps::from_mut(&self.inner, borrowed_ts);
            if let Err(error) = reentrant_ops.sync_keyboard_openclose(false) {
                error!("Unable to sync lang mode: {error:#}");
                return Err(E_UNEXPECTED.into());
            }
            should_handle
        };
        Ok(should_handle.into())
    }

    fn OnKeyDown(&self, pic: Ref<ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        let _fp = FpGuard::enter();
        let _tail = TailGuard(self);
        debug!(wparam:?, lparam:?; "on_keydown");
        self.key_busy.set(true);
        let handled = {
            let Ok(mut borrowed_ts) = self.inner.try_borrow_mut() else {
                debug!("text service is busy, leaving the key to the program");
                return Ok(FALSE);
            };
            let Some(ts) = borrowed_ts.as_mut() else {
                return Ok(FALSE);
            };
            let ev = SystemKeyboardEvent::new(wparam.0 as u16, lparam.0);
            match ts.on_keydown(pic.ok()?, ev) {
                Ok(v) => v,
                Err(error) => {
                    error!("Unable to handle OnKeyDown: {error:#}");
                    return Err(E_UNEXPECTED.into());
                }
            }
        };
        Ok(handled.into())
    }

    fn OnKeyUp(&self, pic: Ref<ITfContext>, wparam: WPARAM, lparam: LPARAM) -> Result<BOOL> {
        let _fp = FpGuard::enter();
        let _tail = TailGuard(self);
        debug!(wparam:?, lparam:?; "on_keyup");
        self.key_busy.set(false);
        let handled = {
            let Ok(mut borrowed_ts) = self.inner.try_borrow_mut() else {
                debug!("text service is busy, leaving the key to the program");
                return Ok(FALSE);
            };
            let Some(ts) = borrowed_ts.as_mut() else {
                return Ok(FALSE);
            };
            let ev = SystemKeyboardEvent::new(wparam.0 as u16, lparam.0);
            let handled = match ts.on_keyup(pic.ok()?, ev) {
                Ok(v) => v,
                Err(error) => {
                    error!("Unable to handle OnKeyUp: {error:#}");
                    return Err(E_UNEXPECTED.into());
                }
            };
            let reentrant_ops = ReentrantOps::from_mut(&self.inner, borrowed_ts);
            if let Err(error) = reentrant_ops.sync_keyboard_openclose(false) {
                error!("Unable to sync lang mode: {error:#}");
                return Err(E_UNEXPECTED.into());
            }
            handled
        };
        Ok(handled.into())
    }

    fn OnPreservedKey(&self, _pic: Ref<ITfContext>, _rguid: *const GUID) -> Result<BOOL> {
        Ok(FALSE)
    }
}

impl ITfTextEditSink_Impl for TextService_Impl {
    fn OnEndEdit(
        &self,
        pic: Ref<ITfContext>,
        ecreadonly: u32,
        peditrecord: Ref<ITfEditRecord>,
    ) -> Result<()> {
        let _fp = FpGuard::enter();
        // 忙碌時的變動是自己造成的
        let caret = self
            .inner
            .try_borrow()
            .ok()
            .and_then(|ts| ts.as_ref()?.watched_caret());
        let Some(caret) = caret else {
            return Ok(());
        };
        // 程式收到文字後常會再回報一次選取範圍，要比對位置才知道是不是真的移動了
        let moved = unsafe { peditrecord.ok()?.GetSelectionStatus()? }.as_bool()
            && caret_moved(pic.ok()?, ecreadonly, &caret)?;
        if moved {
            self.handle_or_defer(Deferred::CaretMoved);
        }
        Ok(())
    }
}

impl ITfCompositionSink_Impl for TextService_Impl {
    fn OnCompositionTerminated(
        &self,
        ecwrite: u32,
        pcomposition: Ref<ITfComposition>,
    ) -> Result<()> {
        let _fp = FpGuard::enter();
        let _tail = TailGuard(self);
        debug!("on_composition_terminated");
        // This is called by TSF when our composition is terminated by others.
        // For example, when the user click on another text editor and the input focus is
        // grabbed by others, we're ``forced'' to terminate current composition.
        // If we end the composition by calling ITfComposition::EndComposition() ourselves,
        // this event is not triggered.
        let Ok(mut borrowed_ts) = self.inner.try_borrow_mut() else {
            // Some sync EditSession can trigger reentrant. We will handle them in the handler's tail.
            debug!("reentrent detected, deferring on_composition_terminated to tail handler");
            self.composition_terminated.set(true);
            return Ok(());
        };
        let Some(ts) = borrowed_ts.as_mut() else {
            return Ok(());
        };
        if let Some(composition) = pcomposition.as_ref()
            && let Err(error) = ts.on_composition_terminated(ecwrite, composition)
        {
            error!("failed to properly terminate composition: {error:#}");
        }

        Ok(())
    }
}

impl ITfCompartmentEventSink_Impl for TextService_Impl {
    fn OnChange(&self, rguid: *const GUID) -> Result<()> {
        let _fp = FpGuard::enter();
        let _tail = TailGuard(self);
        if let Some(rguid) = unsafe { rguid.as_ref() } {
            debug!(rguid:?; "compartment::on_change");
            if self.inner.try_borrow().is_err() {
                if rguid == &GUID_COMPARTMENT_KEYBOARD_OPENCLOSE {
                    self.handle_or_defer(Deferred::OpencloseChanged);
                }
                return Ok(());
            }
            if self.syncs_openclose() {
                if let Err(error) = self.sync_compartment_change(rguid) {
                    error!("Unable to handle compartment change: {error:#}");
                    return Err(E_UNEXPECTED.into());
                }
            } else {
                let Ok(mut borrowed_ts) = self.inner.try_borrow_mut() else {
                    debug!("reentrent detected - abort compartment::on_change");
                    return Ok(());
                };
                let Some(ts) = borrowed_ts.as_mut() else {
                    error!("text_service is not initialized");
                    return Ok(());
                };
                if let Err(error) = ts.on_compartment_change(rguid) {
                    error!("Unable to handle compartment change: {error:#}");
                    return Err(E_UNEXPECTED.into());
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::{
        Foundation::{LPARAM, WPARAM},
        UI::TextServices::*,
    };
    use windows_core::{ComObject, Interface};

    use super::{CommandType, IFnRunCommand, TextService};

    /// 外層的處理還握著狀態時，從 COM 介面呼叫回呼，再放開狀態。
    ///
    /// 回呼不能 unwind，若在裡面 panic，整個測試程式會直接中止，與實際的當機相同。
    fn call_while_busy<T: Interface>(f: impl FnOnce(&T)) -> ComObject<TextService>
    where
        TextService: windows_core::ComObjectInner,
    {
        let service = ComObject::new(TextService::new());
        let sink: T = service.cast().unwrap();
        let busy = service.inner.borrow_mut();
        f(&sink);
        drop(busy);
        service
    }

    #[test]
    fn focus_change_while_busy_is_handled_afterwards() {
        let service = call_while_busy(|sink: &ITfThreadMgrEventSink| unsafe {
            sink.OnSetFocus(None, None).unwrap();
            sink.OnSetFocus(None, None).unwrap();
        });
        assert_eq!(2, service.deferred.borrow().len());
        service.tail_handler();
        assert!(service.deferred.borrow().is_empty());
    }

    #[test]
    fn thread_focus_change_while_busy_is_handled_afterwards() {
        let service = call_while_busy(|sink: &ITfThreadFocusSink| unsafe {
            sink.OnSetThreadFocus().unwrap();
            sink.OnKillThreadFocus().unwrap();
        });
        assert_eq!(2, service.deferred.borrow().len());
        service.tail_handler();
        assert!(service.deferred.borrow().is_empty());
    }

    #[test]
    fn openclose_change_while_busy_is_handled_afterwards() {
        let service = call_while_busy(|sink: &ITfCompartmentEventSink| unsafe {
            sink.OnChange(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE).unwrap();
        });
        assert_eq!(1, service.deferred.borrow().len());
        service.tail_handler();
        assert!(service.deferred.borrow().is_empty());
    }

    #[test]
    fn edits_while_busy_are_our_own() {
        let service = call_while_busy(|sink: &ITfTextEditSink| unsafe {
            sink.OnEndEdit(None, 0, None).unwrap();
        });
        assert!(service.deferred.borrow().is_empty());
    }

    #[test]
    fn deactivate_while_busy_is_handled_afterwards() {
        let service = call_while_busy(|tip: &ITfTextInputProcessor| unsafe {
            tip.Deactivate().unwrap();
        });
        assert_eq!(1, service.deferred.borrow().len());
        service.tail_handler();
        assert!(service.deferred.borrow().is_empty());
    }

    #[test]
    fn keys_while_busy_are_left_to_the_program() {
        call_while_busy(|sink: &ITfKeyEventSink| unsafe {
            let (w, l) = (WPARAM(0x41), LPARAM(0));
            assert!(!sink.OnTestKeyDown(None, w, l).unwrap().as_bool());
            assert!(!sink.OnKeyDown(None, w, l).unwrap().as_bool());
            assert!(!sink.OnTestKeyUp(None, w, l).unwrap().as_bool());
            assert!(!sink.OnKeyUp(None, w, l).unwrap().as_bool());
        });
    }

    #[test]
    fn command_while_busy_is_ignored() {
        call_while_busy(|command: &IFnRunCommand| unsafe {
            command.on_command(0, CommandType::Menu);
        });
    }

    #[test]
    fn interrupted_composition_while_busy_is_kept_for_the_outer_handler() {
        let service = call_while_busy(|sink: &ITfThreadFocusSink| unsafe {
            let composition: ITfCompositionSink = sink.cast().unwrap();
            composition.OnCompositionTerminated(0, None).unwrap();
            // 這個回呼也會收尾，但狀態還被握著，不能把紀錄清掉
            sink.OnKillThreadFocus().unwrap();
        });
        assert!(service.composition_terminated.get());
        service.tail_handler();
        assert!(!service.composition_terminated.get());
    }
}

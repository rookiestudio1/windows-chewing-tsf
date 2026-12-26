// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (c) 2026 Kan-Ru Chen

use std::cell::{Cell, RefCell};
use std::mem::ManuallyDrop;
use std::ops::Deref;
use std::ptr;
use std::rc::Rc;

use log::{debug, error};
use windows::Win32::Foundation::{E_FAIL, FALSE, RECT};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::TextServices::{
    GUID_PROP_ATTRIBUTE, INSERT_TEXT_AT_SELECTION_FLAGS, ITfComposition, ITfCompositionSink,
    ITfContext, ITfContextComposition, ITfEditSession, ITfEditSession_Impl, ITfInsertAtSelection,
    ITfRange, TF_AE_END, TF_ANCHOR_END, TF_ANCHOR_START, TF_CONTEXT_EDIT_CONTEXT_FLAGS,
    TF_DEFAULT_SELECTION, TF_IAS_QUERYONLY, TF_SELECTION, TfActiveSelEnd,
};
use windows::Win32::UI::WindowsAndMessaging::{GetClassNameW, USER_DEFAULT_SCREEN_DPI};
use windows_core::{BOOL, ComObject, HSTRING, Interface, Param, Result, implement};

use super::chewing::CompositionString;
use super::preedit::utf16_len;
use super::ui_elements::CandidateList;
use crate::ui::gfx::get_dpi_for_window;

pub(crate) fn request_edit_session(
    context: &ITfContext,
    tid: u32,
    session_iface: impl Param<ITfEditSession>,
    flags: TF_CONTEXT_EDIT_CONTEXT_FLAGS,
) {
    unsafe {
        match context.RequestEditSession(tid, session_iface, flags) {
            Err(e) => error!("failed to request edit session: {e}"),
            Ok(res) => {
                if let Err(e) = res.ok() {
                    error!("edit session request returned error: {e}");
                }
            }
        }
    }
}

fn set_selection(
    context: &ITfContext,
    ec: u32,
    range: ITfRange,
    active_sel_end: TfActiveSelEnd,
) -> Result<()> {
    let mut selections = [TF_SELECTION::default(); 1];
    selections[0].range = ManuallyDrop::new(Some(range));
    selections[0].style.ase = active_sel_end;
    selections[0].style.fInterimChar = FALSE;
    let result = unsafe { context.SetSelection(ec, &selections) };
    let [TF_SELECTION { range, .. }] = selections;
    ManuallyDrop::into_inner(range);
    result
}

#[implement(ITfEditSession)]
pub(super) struct InsertText {
    context: ITfContext,
    text: HSTRING,
}

impl InsertText {
    pub(super) fn new(context: ITfContext, text: HSTRING) -> InsertText {
        Self { context, text }
    }
}

impl ITfEditSession_Impl for InsertText_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let insert_at_selection: ITfInsertAtSelection = self.context.cast()?;
        unsafe {
            let range = insert_at_selection.InsertTextAtSelection(
                ec,
                INSERT_TEXT_AT_SELECTION_FLAGS(0),
                &self.text,
            )?;
            range.Collapse(ec, TF_ANCHOR_END)?;
            set_selection(&self.context, ec, range, TF_AE_END)?;
        }
        Ok(())
    }
}

#[implement(ITfEditSession)]
pub(super) struct SetCompositionString {
    context: ITfContext,
    composition: Rc<RefCell<Option<ITfComposition>>>,
    composition_sink: ITfCompositionSink,
    da_atom: [VARIANT; 2],
    pending: Rc<RefCell<Option<CompositionString>>>,
}

impl SetCompositionString {
    pub(super) fn new(
        context: ITfContext,
        composition: Rc<RefCell<Option<ITfComposition>>>,
        composition_sink: ITfCompositionSink,
        da_atom: [VARIANT; 2],
        pending: Rc<RefCell<Option<CompositionString>>>,
    ) -> SetCompositionString {
        Self {
            context,
            composition,
            composition_sink,
            da_atom,
            pending,
        }
    }
}

/// GPUI 程式（Zed、Herdr 等）行高的一半，以 100% 縮放的像素計算。
///
/// 這些程式不會回報行高，只能取比一般字級略大的值。
const GPUI_HALF_LINE: f32 = 16.0;

/// 文字所在的那一行。`class` 為視窗類別名稱，`scale` 為視窗的縮放比例。
///
/// GPUI 以 IMM32 回報的位置是一行的中間，不是上緣，系統又假設字高固定，
/// 直接使用會讓候選視窗蓋住文字。
fn line_around(rect: RECT, class: &str, scale: f32) -> RECT {
    if class != "Zed::Window" {
        return rect;
    }
    let half = (GPUI_HALF_LINE * scale).round() as i32;
    RECT {
        top: rect.top - half,
        bottom: rect.top + half,
        ..rect
    }
}

/// `range` 在螢幕上的位置。有些程式在排版完成前會回報空白的位置。
fn text_rect(context: &ITfContext, ec: u32, range: &ITfRange) -> Result<RECT> {
    unsafe {
        let view = context.GetActiveView()?;
        let (mut rect, mut clipped) = (RECT::default(), BOOL::default());
        view.GetTextExt(ec, range, &mut rect, &mut clipped)?;
        // 沒有視窗的環境維持原本的位置
        let Ok(hwnd) = view.GetWnd() else {
            return Ok(rect);
        };
        if rect == RECT::default() || hwnd.is_invalid() {
            return Ok(rect);
        }
        let mut class = [0; 64];
        let len = GetClassNameW(hwnd, &mut class) as usize;
        let class = String::from_utf16_lossy(&class[..len]);
        let scale = get_dpi_for_window(hwnd) / USER_DEFAULT_SCREEN_DPI as f32;
        Ok(line_around(rect, &class, scale))
    }
}

/// 將候選視窗移到 `range` 中第 `offset` 個字的下方。
fn move_below(
    context: &ITfContext,
    ec: u32,
    range: &ITfRange,
    offset: i32,
    list: &CandidateList,
) -> Result<()> {
    let rect = unsafe {
        let ch = range.Clone()?;
        let mut moved = 0;
        ch.Collapse(ec, TF_ANCHOR_START)?;
        ch.ShiftEnd(ec, offset + 1, &mut moved, ptr::null())?;
        ch.ShiftStart(ec, offset, &mut moved, ptr::null())?;
        text_rect(context, ec, &ch)?
    };
    if rect != RECT::default() {
        list.follow(rect);
    }
    Ok(())
}

impl ITfEditSession_Impl for SetCompositionString_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let mut anchor = None;
        unsafe {
            if self.composition.borrow().is_none() && self.pending.borrow().is_some() {
                debug!("starting a new composition");
                let context_composition: ITfContextComposition = self.context.cast()?;
                let insert_at_selection: ITfInsertAtSelection = self.context.cast()?;
                // XXX some text store reads the text buffer even if the length is 0
                // HSTRING handles this correctly by always pointing to an null terminated empty buffer.
                let range = insert_at_selection.InsertTextAtSelection(
                    ec,
                    TF_IAS_QUERYONLY,
                    &HSTRING::new(),
                )?;
                // XXX even though MS document says pSink is optional,
                // StartComposition fails if NULL is passed.
                let composition =
                    context_composition.StartComposition(ec, &range, &self.composition_sink);
                if let Err(error) = &composition {
                    error!("unable to start composition: {error}");
                }
                self.composition.replace(Some(composition?));
            }
            // 應用程式可能在寫入途中結束組字，那時會清除這兩個內容，所以呼叫期間不能握著借用
            let composition = self.composition.borrow().clone();
            let pending = self.pending.borrow().clone();
            if let Some(composition) = composition
                && let Some(pending) = pending
            {
                let range = composition.GetRange()?;
                debug!(range:?, commit=pending.commit, preedit=pending.preedit; "set composition string");
                let text = HSTRING::from(format!("{}{}", pending.commit, pending.preedit));
                // Set text then shift the range to commit the string.
                // It seems Cicero doesn't handle multiple edit session very well, so we do
                // the commit and update composition in one single transaction.
                if let Err(error) = range.SetText(ec, 0, &text) {
                    error!("set composition string failed: {error}");
                }
                let mut moved = 0;
                range.ShiftStart(
                    ec,
                    utf16_len(&pending.commit) as i32,
                    &mut moved,
                    ptr::null(),
                )?;
                composition.ShiftStart(ec, &range)?;
                let disp_attr_prop = self.context.GetProperty(&GUID_PROP_ATTRIBUTE)?;
                let mut atoms = self.da_atom.iter().cycle().skip(pending.first_attribute);
                for seg in &pending.segments {
                    let segment_range = range.Clone()?;
                    segment_range.Collapse(ec, TF_ANCHOR_START)?;
                    segment_range.ShiftEnd(ec, seg.1 as i32, &mut moved, ptr::null())?;
                    segment_range.ShiftStart(ec, seg.0 as i32, &mut moved, ptr::null())?;
                    if let Err(error) =
                        disp_attr_prop.SetValue(ec, &segment_range, atoms.next().unwrap())
                    {
                        error!("set display attribute failed: {error}");
                    }
                }

                let cursor_range = range.Clone()?;
                let mut moved = 0;
                cursor_range.Collapse(ec, TF_ANCHOR_START)?;
                cursor_range.ShiftEnd(ec, pending.cursor as i32, &mut moved, ptr::null())?;
                cursor_range.ShiftStart(ec, pending.cursor as i32, &mut moved, ptr::null())?;
                set_selection(&self.context, ec, cursor_range, TF_AE_END)?;
                if let Some((offset, list)) = &pending.anchor {
                    anchor = Some((range, *offset as i32, list.clone()));
                }
            }
        }
        if let Some((range, offset, list)) = anchor
            && let Err(error) = move_below(&self.context, ec, &range, offset, &list)
        {
            debug!("unable to locate the composition, keep the window in place: {error}");
        }
        Ok(())
    }
}

#[implement(ITfEditSession)]
pub(super) struct EndComposition {
    context: ITfContext,
    composition: Rc<RefCell<Option<ITfComposition>>>,
}

impl EndComposition {
    pub(super) fn new(
        context: ITfContext,
        composition: Rc<RefCell<Option<ITfComposition>>>,
    ) -> EndComposition {
        Self {
            context,
            composition,
        }
    }
    pub(super) fn will_end_composition(
        context: &ITfContext,
        composition: &ITfComposition,
        ec: u32,
    ) -> Result<()> {
        unsafe {
            let composition_range = composition
                .GetRange()
                .inspect_err(|_| debug!("failed to get composition range"))?;
            let disp_attr_prop = context.GetProperty(&GUID_PROP_ATTRIBUTE)?;
            disp_attr_prop
                .Clear(ec, &composition_range)
                .inspect_err(|_| debug!("failed to clear display attribute"))?;

            composition_range.Collapse(ec, TF_ANCHOR_END)?;
            composition.ShiftStart(ec, &composition_range)?;
            composition.ShiftEnd(ec, &composition_range)?;
            set_selection(context, ec, composition_range, TF_AE_END)?;
        }
        Ok(())
    }
}

impl ITfEditSession_Impl for EndComposition_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        debug!("end composition");
        let Some(composition) = self.composition.take() else {
            debug!("composition is none, skip");
            return Ok(());
        };
        EndComposition::will_end_composition(&self.context, &composition, ec)
            .inspect_err(|e| debug!("failed in finalize composition: {e:?}"))?;
        unsafe {
            composition
                .EndComposition(ec)
                .inspect_err(|e| debug!("failed in EndComposition: {e:?}"))?;
        }
        Ok(())
    }
}

/// 目前的選取範圍。
pub(super) fn selected_range(context: &ITfContext, ec: u32) -> Result<ITfRange> {
    let mut selection = [TF_SELECTION::default(); 1];
    let mut len = 0;
    unsafe { context.GetSelection(ec, TF_DEFAULT_SELECTION, &mut selection, &mut len)? };
    let [TF_SELECTION { range, .. }] = selection;
    ManuallyDrop::into_inner(range).ok_or_else(|| E_FAIL.into())
}

/// 游標是否已經不在 `caret`，或是選取了文字。
pub(super) fn caret_moved(context: &ITfContext, ec: u32, caret: &ITfRange) -> Result<bool> {
    let now = selected_range(context, ec)?;
    unsafe {
        let same = now.IsEqualStart(ec, caret, TF_ANCHOR_START)?.as_bool();
        Ok(!same || !now.IsEmpty(ec)?.as_bool())
    }
}

/// 送出文字之後的游標。還沒寫入完成，或使用者已經做了其他事時為 `None`。
pub(super) type Caret = Rc<RefCell<Option<ITfRange>>>;

/// 記住送出文字之後的游標，並將預測視窗移到它的下方。
///
/// 要在寫入文字的要求之後提出，執行時才會是新的位置。
#[implement(ITfEditSession)]
pub(super) struct FollowCaret {
    context: ITfContext,
    caret: Caret,
    list: Option<ComObject<CandidateList>>,
    /// 程式還沒排版完成、查不到新的位置時使用。
    fallback: RECT,
}

impl FollowCaret {
    pub(super) fn new(
        context: ITfContext,
        caret: Caret,
        list: Option<ComObject<CandidateList>>,
        fallback: RECT,
    ) -> FollowCaret {
        Self {
            context,
            caret,
            list,
            fallback,
        }
    }
}

impl ITfEditSession_Impl for FollowCaret_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let range = selected_range(&self.context, ec)?;
        self.caret.replace(Some(range.clone()));
        if let Some(list) = &self.list {
            let rect = text_rect(&self.context, ec, &range).unwrap_or_default();
            let known = [rect, self.fallback]
                .into_iter()
                .find(|rect| *rect != RECT::default());
            if let Some(rect) = known {
                list.reveal(rect);
            }
        }
        Ok(())
    }
}

#[implement(ITfEditSession)]
pub(super) struct SelectionRect {
    context: ITfContext,
    rect: Cell<RECT>,
}

impl SelectionRect {
    pub(super) fn new(context: ITfContext) -> SelectionRect {
        Self {
            context,
            rect: Cell::default(),
        }
    }
    pub(super) fn rect(&self) -> RECT {
        self.rect.get()
    }
}

impl ITfEditSession_Impl for SelectionRect_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let mut selection = [TF_SELECTION::default(); 1];
        let mut selection_len = 0;
        unsafe {
            self.context.GetSelection(
                ec,
                TF_DEFAULT_SELECTION,
                &mut selection,
                &mut selection_len,
            )?;
            if let Some(sel_range) = &selection[0].range.deref() {
                let rc = text_rect(&self.context, ec, sel_range)?;
                // Position is in application coordinate space. If we ever want to use a separate rendering
                // process again, we need to translate this to global coordinate with
                // LogicalToPhysicalPointForPerMonitorDPI.
                self.rect.set(rc);
            }
        }
        let [TF_SELECTION { range, .. }] = selection;
        ManuallyDrop::into_inner(range);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::RECT;

    use super::line_around;

    #[test]
    fn gpui_reports_the_middle_of_the_line() {
        // 行的範圍是 100 到 124，GPUI 回報 112，系統再加上固定的高度 16
        let reported = RECT {
            left: 300,
            top: 112,
            right: 314,
            bottom: 128,
        };
        let line = line_around(reported, "Zed::Window", 1.0);
        assert!(line.top <= 100 && line.bottom >= 124, "{line:?}");
        assert_eq!((300, 314), (line.left, line.right));
        // 放大 200% 時行也是兩倍高
        let line = line_around(reported, "Zed::Window", 2.0);
        assert!(line.top <= 112 - 24 && line.bottom >= 112 + 24, "{line:?}");
        // 其他程式回報的是正確的範圍
        for class in ["Notepad", "Chrome_WidgetWin_1", ""] {
            assert_eq!(reported, line_around(reported, class, 2.0));
        }
    }
}

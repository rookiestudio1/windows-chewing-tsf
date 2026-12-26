// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (c) 2026 Kan-Ru Chen

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use anyhow::{Context, Result};
use chewing::input::keysym::{Keysym, SYM_DOWN, SYM_LEFT, SYM_RETURN, SYM_RIGHT, SYM_UP};
use log::error;
use scoped_error::expect_error;
use taffy::{
    JustifyContent, Line, Position,
    geometry::{Rect as TaffyRect, Size as TaffySize},
    prelude::{AlignItems, Display, FlexDirection, Style, auto, length},
    style_helpers::{line, repeat, span},
    tree::NodeId,
};
use windows::Win32::{
    Foundation::{
        E_FAIL, E_INVALIDARG, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, TRUE, WPARAM,
    },
    Graphics::{
        Direct2D::{
            Common::D2D1_COLOR_F, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory,
            ID2D1DeviceContext, ID2D1Factory1,
        },
        DirectComposition::IDCompositionTarget,
        DirectWrite::{DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory1},
        Dxgi::{
            Common::DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_PRESENT, DXGI_SWAP_CHAIN_FLAG, IDXGISwapChain1,
        },
        Gdi::{BeginPaint, EndPaint, PAINTSTRUCT},
    },
    UI::{
        TextServices::{
            ITfCandidateListUIElement, ITfCandidateListUIElement_Impl, ITfDocumentMgr,
            ITfThreadMgr, ITfUIElement, ITfUIElement_Impl, ITfUIElementMgr, TF_CLUIE_COUNT,
            TF_CLUIE_CURRENTPAGE, TF_CLUIE_DOCUMENTMGR, TF_CLUIE_PAGEINDEX, TF_CLUIE_SELECTION,
            TF_CLUIE_STRING,
        },
        WindowsAndMessaging::{
            CS_IME, GWLP_USERDATA, GetWindowLongPtrW, IDC_ARROW, LoadCursorW, RegisterClassExW,
            SWP_NOMOVE, WINDOWPOS, WM_NCDESTROY, WM_PAINT, WM_WINDOWPOSCHANGING, WNDCLASSEXW,
            WS_CLIPCHILDREN, WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
            WS_EX_TRANSPARENT, WS_POPUP,
        },
    },
};
use windows_core::{
    BOOL, BSTR, ComObject, ComObjectInner, GUID, HSTRING, Interface, PCWSTR,
    Result as WindowsResult, implement, w,
};

use crate::{
    quirk::FpGuard,
    text_service::ui_elements::UiError,
    ui::{
        gfx::{
            clamp_point_to_monitor, create_render_target, create_swapchain,
            create_swapchain_bitmap, d3d11_device, get_dpi_for_point, get_dpi_for_window,
            setup_direct_composition,
        },
        render::{self, FrameGeometry, Panel, TextMeasurer, TextStyle, UiTree},
        window::Window,
    },
};

#[implement(ITfUIElement, ITfCandidateListUIElement)]
pub(crate) struct CandidateList {
    thread_mgr: ITfThreadMgr,
    element_id: Cell<u32>,
    parent: HWND,
    inner: Rc<CandidateListInner>,
    position: Cell<(i32, i32)>,
    /// 已經結束顯示。較晚才執行的編輯工作階段不可讓視窗再次出現。
    ended: Cell<bool>,
    /// 已經由 [`CandidateList::reveal`] 放到文字旁邊。
    placed: Cell<bool>,
}

struct CandidateListInner {
    model: RefCell<Model>,
    view: RefCell<View>,
    /// 下方放不下時要避開的文字上緣。只有即時候選會設定。
    text_top: Cell<Option<i32>>,
}

#[derive(Default)]
pub(crate) struct Model {
    pub(crate) items: Vec<String>,
    /// 第 0 筆是整句，獨佔一列。
    pub(crate) has_sentence: bool,
    /// 是否顯示選字鍵的標號。
    pub(crate) show_selkeys: bool,
    pub(crate) selkeys: Vec<u16>,
    /// 總頁數，0 代表不顯示頁碼。
    pub(crate) total_page: u32,
    pub(crate) current_page: u32,
    pub(crate) font_family: HSTRING,
    pub(crate) font_size: f32,
    pub(crate) cand_per_row: u32,
    pub(crate) use_cursor: bool,
    pub(crate) current_sel: usize,
    pub(crate) selkey_color: D2D1_COLOR_F,
    pub(crate) highlight_selkey_color: D2D1_COLOR_F,
    pub(crate) fg_color: D2D1_COLOR_F,
    pub(crate) bg_color: D2D1_COLOR_F,
    pub(crate) highlight_fg_color: D2D1_COLOR_F,
    pub(crate) highlight_bg_color: D2D1_COLOR_F,
    pub(crate) border_color: D2D1_COLOR_F,
}

pub(crate) enum FilterKeyResult {
    Handled,
    HandledCommit,
    NotHandled,
}

extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let _fp = FpGuard::enter();

    let this = unsafe {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const CandidateListInner;
        if ptr.is_null() {
            // not initialized yet
            return crate::ui::window::wnd_proc(hwnd, msg, wparam, lparam);
        }
        let weak = Weak::from_raw(ptr);
        let this = weak.upgrade();
        let _ = weak.into_raw();
        match this {
            Some(t) => t,
            None => return crate::ui::window::wnd_proc(hwnd, msg, wparam, lparam),
        }
    };
    match msg {
        WM_NCDESTROY => unsafe {
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const CandidateListInner;
            let _ = Weak::from_raw(ptr);
            LRESULT(0)
        },
        WM_PAINT => {
            let view = this.view.borrow();
            let model = this.model.borrow();
            let mut ps = PAINTSTRUCT::default();
            unsafe { BeginPaint(hwnd, &mut ps) };
            let _ = view.on_paint(&model);
            let _ = unsafe { EndPaint(hwnd, &ps) };
            LRESULT(0)
        }
        WM_WINDOWPOSCHANGING => {
            let pos = lparam.0 as *mut WINDOWPOS;
            if let Some(pos) = unsafe { pos.as_mut() } {
                let view = this.view.borrow();
                let model = this.model.borrow();
                let dpi = get_dpi_for_point(POINT { x: pos.x, y: pos.y });
                if let Ok(Some(scene)) = view.build_scene(&model) {
                    let (x, y) = scene.frame.window_origin(pos.x, pos.y, dpi);
                    let (cx, cy) = scene.frame.window_size(dpi);
                    if cx > 0.0 && cy > 0.0 {
                        pos.cx = cx as i32;
                        pos.cy = cy as i32;
                        if !pos.flags.contains(SWP_NOMOVE) {
                            // 面板下緣對齊文字上緣，扣掉陰影的寬度
                            let above = this.text_top.get().map(|top| top - pos.cy + (pos.y - y));
                            (pos.x, pos.y) = clamp_point_to_monitor(x, y, pos.cx, pos.cy, above);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        _ => crate::ui::window::wnd_proc(hwnd, msg, wparam, lparam),
    }
}

enum View {
    Dummy,
    Rendered {
        _factory: ID2D1Factory1,
        _dcomptarget: IDCompositionTarget,
        dwrite_factory: IDWriteFactory1,
        target: ID2D1DeviceContext,
        swapchain: IDXGISwapChain1,
        window: Window,
    },
}

const ROW_SPACING: f32 = 4.0;
const COL_SPACING: f32 = 6.0;
const MARGIN: f32 = 10.0;

const HIGHLIGHT_PAD_X: f32 = 4.0;
const HIGHLIGHT_PAD_Y: f32 = 2.0;

struct Scene {
    tree: UiTree,
    measurer: TextMeasurer,
    root: NodeId,
    frame: FrameGeometry,
}

impl View {
    fn rendered(parent: HWND, user_data: Weak<CandidateListInner>) -> Result<View, UiError> {
        expect_error("Failed to create new RenderedView", || {
            let window = Window::new();
            window.create(
                parent,
                w!("ChewingCandidateListWindow"),
                WS_POPUP | WS_CLIPCHILDREN,
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_TRANSPARENT,
                user_data.into_raw().cast(),
            );
            unsafe {
                let factory: ID2D1Factory1 =
                    D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
                let dwrite_factory: IDWriteFactory1 =
                    DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
                let device = d3d11_device()?;
                let target = create_render_target(&factory, &device)?;
                let swapchain = create_swapchain(&device, 10, 10)?;
                let dpi = get_dpi_for_window(window.hwnd());
                target.SetDpi(dpi, dpi);
                create_swapchain_bitmap(&swapchain, &target)?;
                let dcomptarget = setup_direct_composition(&device, window.hwnd(), &swapchain)?;
                Ok(View::Rendered {
                    _factory: factory,
                    _dcomptarget: dcomptarget,
                    dwrite_factory,
                    target,
                    swapchain,
                    window,
                })
            }
        })
    }

    fn window(&self) -> Option<&Window> {
        match self {
            View::Dummy => None,
            View::Rendered { window, .. } => Some(window),
        }
    }

    fn build_scene(&self, model: &Model) -> Result<Option<Scene>> {
        let View::Rendered { dwrite_factory, .. } = self else {
            return Ok(None);
        };
        if model.items.is_empty() {
            return Ok(None);
        }

        let mut measurer = TextMeasurer::new(dwrite_factory);
        let family = model.font_family.to_string();
        let item_style = TextStyle::new(family.clone(), model.font_size, model.fg_color);
        let selkey_style = TextStyle::new(family.clone(), model.font_size, model.selkey_color);
        let page_style = TextStyle::new(family, model.font_size / 1.5, model.fg_color);

        let selkey_labels: Vec<String> = if model.show_selkeys {
            let keys = model.selkeys.iter();
            keys.map(|key| format!("{}.", char::from_u32(*key as u32).unwrap_or('?')))
                .collect()
        } else {
            vec![]
        };

        // All label tracks must use the same width. Measure the widest label once.
        let selkey_width = measure_widest_label(&mut measurer, &selkey_labels, &selkey_style)?;

        let words = model.items.len() - usize::from(model.has_sentence);
        let cols = (model.cand_per_row as usize).clamp(1, words.max(1));
        // 有標號時每個候選佔兩欄：標號與文字
        let tracks = if model.show_selkeys { 2 } else { 1 };

        let panel = Panel::message_box(model.bg_color, model.border_color);
        let bleed = panel.bleed();

        let mut tree = UiTree::new();
        let mut sentence_children: Vec<NodeId> = vec![];
        let mut grid_children: Vec<NodeId> = Vec::with_capacity(model.items.len() * 2 + 1);

        for (i, text) in model.items.iter().enumerate() {
            let selected = model.use_cursor && i == model.current_sel;
            let is_sentence = model.has_sentence && i == 0;
            let (row, col) = cell_of(i, cols, model.has_sentence);
            // 整句放在自己的格子裡，長度不影響下方各欄的寬度
            let (row, children) = if is_sentence {
                (0, &mut sentence_children)
            } else {
                (row - usize::from(model.has_sentence), &mut grid_children)
            };
            let grid_row = Line {
                start: line((row as i16) + 1),
                end: span(1),
            };

            // highlight
            if selected {
                let highlight = render::panel_node(
                    &mut tree,
                    Style {
                        position: Position::Absolute,
                        inset: TaffyRect {
                            left: length(-HIGHLIGHT_PAD_X),
                            right: length(-HIGHLIGHT_PAD_X),
                            top: length(-HIGHLIGHT_PAD_Y),
                            bottom: length(-HIGHLIGHT_PAD_Y),
                        },
                        grid_row: grid_row.clone(),
                        // spans both the label and the candidate cell
                        grid_column: Line {
                            start: line((col * tracks + 1) as i16),
                            end: span(tracks as u16),
                        },
                        ..Default::default()
                    },
                    &[],
                    Some(Panel::highlight(model.highlight_bg_color)),
                )?;
                // 先畫反白，文字才會在上面
                children.insert(0, highlight);
            }

            if model.show_selkeys {
                let sel_node = render::text_node(
                    &mut tree,
                    Style {
                        grid_row: grid_row.clone(),
                        grid_column: Line {
                            start: line((col * tracks + 1) as i16),
                            end: span(1),
                        },
                        // right-align the label inside its fixed-width grid area
                        justify_self: Some(AlignItems::END),
                        ..Default::default()
                    },
                    selkey_labels.get(i).cloned().unwrap_or_default(),
                    TextStyle {
                        color: if selected {
                            model.highlight_selkey_color
                        } else {
                            model.selkey_color
                        },
                        ..selkey_style.clone()
                    },
                )?;
                children.push(sel_node);
            }

            let fg = if selected {
                model.highlight_fg_color
            } else {
                model.fg_color
            };
            let text = if is_sentence {
                wrap_sentence(text, SENTENCE_WIDTH)
            } else {
                text.clone()
            };
            let cand_node = render::text_node(
                &mut tree,
                Style {
                    grid_row,
                    grid_column: Line {
                        start: line((col * tracks + tracks) as i16),
                        end: span(1),
                    },
                    ..Default::default()
                },
                text,
                TextStyle::new(item_style.font_family.clone(), item_style.font_size, fg),
            )?;
            children.push(cand_node);
        }

        let grid_style = |columns| Style {
            display: Display::Grid,
            position: Position::Relative,
            grid_template_columns: columns,
            grid_auto_rows: vec![auto()],
            gap: TaffySize {
                width: length(if model.show_selkeys {
                    COL_SPACING
                } else {
                    WORD_SPACING
                }),
                height: length(ROW_SPACING),
            },
            // 整句較長時，下方各欄不跟著撐開
            justify_content: if model.has_sentence {
                JustifyContent::START
            } else {
                <Style>::default().justify_content
            },
            justify_items: AlignItems::START,
            align_items: AlignItems::START,
            ..Default::default()
        };
        let mut rows: Vec<NodeId> = vec![];
        if !sentence_children.is_empty() {
            rows.push(tree.new_with_children(grid_style(vec![auto()]), &sentence_children)?);
        }
        if !grid_children.is_empty() {
            let columns = if model.show_selkeys {
                // For each candidate column: fixed label track + auto candidate track.
                vec![repeat(cols as u16, vec![length(selkey_width), auto()])]
            } else {
                vec![repeat(cols as u16, vec![auto()])]
            };
            rows.push(tree.new_with_children(grid_style(columns), &grid_children)?);
        }

        if model.total_page > 0 {
            let badge = render::text_node(
                &mut tree,
                Style::default(),
                format!("{} / {}", model.current_page, model.total_page),
                page_style,
            )?;
            let page_row = tree.new_with_children(
                Style {
                    display: Display::Flex,
                    justify_content: JustifyContent::END,
                    ..Default::default()
                },
                &[badge],
            )?;
            rows.push(page_row);
        }

        let content = tree.new_with_children(
            Style {
                display: Display::Flex,
                flex_direction: FlexDirection::Column,
                gap: TaffySize {
                    width: length(0.0),
                    height: length(ROW_SPACING),
                },
                ..Default::default()
            },
            &rows,
        )?;

        let boxed = render::panel_node(
            &mut tree,
            Style {
                display: Display::Flex,
                padding: TaffyRect {
                    left: length(MARGIN),
                    right: length(MARGIN),
                    top: length(MARGIN),
                    bottom: length(MARGIN),
                },
                ..Default::default()
            },
            &[content],
            Some(panel),
        )?;

        let root = tree.new_with_children(
            Style {
                padding: TaffyRect {
                    left: length(bleed),
                    right: length(bleed),
                    top: length(bleed),
                    bottom: length(bleed),
                },
                ..Default::default()
            },
            &[boxed],
        )?;

        let size = render::compute_layout(&mut tree, root, &mut measurer)?;

        Ok(Some(Scene {
            tree,
            measurer,
            root,
            frame: FrameGeometry::new(bleed, size),
        }))
    }

    fn on_paint(&self, model: &Model) -> Result<()> {
        let View::Rendered {
            target,
            swapchain,
            window,
            ..
        } = self
        else {
            return Ok(());
        };
        let Some(mut scene) = self.build_scene(model)? else {
            return Ok(());
        };

        let dpi = get_dpi_for_window(window.hwnd());
        let (hw_width, hw_height) = scene.frame.window_size(dpi);

        unsafe {
            target.SetTarget(None);
            swapchain.ResizeBuffers(
                0,
                hw_width as u32,
                hw_height as u32,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
            target.SetDpi(dpi, dpi);
        }
        create_swapchain_bitmap(swapchain, target)?;

        unsafe {
            target.BeginDraw();
            render::paint(
                &scene.tree,
                scene.root,
                target,
                &mut scene.measurer,
                taffy::geometry::Point { x: 0.0, y: 0.0 },
            )?;
            target.EndDraw(None, None)?;

            swapchain
                .Present(1, DXGI_PRESENT(0))
                .ok()
                .context("unable to present buffer")?;
        }

        Ok(())
    }
}

/// 第幾筆候選在第幾列第幾欄。
fn cell_of(index: usize, cols: usize, has_sentence: bool) -> (usize, usize) {
    if !has_sentence {
        (index / cols, index % cols)
    } else if index == 0 {
        (0, 0)
    } else {
        ((index - 1) / cols + 1, (index - 1) % cols)
    }
}

/// 沒有標號時，候選之間的距離。
const WORD_SPACING: f32 = 14.0;

/// 整句每列最多的字數。
const SENTENCE_WIDTH: usize = 24;

/// 每 `width` 個字換行，避免視窗超出螢幕。
fn wrap_sentence(text: &str, width: usize) -> String {
    let mut wrapped = String::with_capacity(text.len());
    for (i, ch) in text.chars().enumerate() {
        if i > 0 && i % width == 0 {
            wrapped.push('\n');
        }
        wrapped.push(ch);
    }
    wrapped
}

fn measure_widest_label(
    measurer: &mut TextMeasurer,
    labels: &[String],
    style: &TextStyle,
) -> Result<f32> {
    if labels.is_empty() {
        return Ok(0.0);
    }

    let mut tree = UiTree::new();
    let children = labels
        .iter()
        .map(|label| render::text_node(&mut tree, Style::default(), label.clone(), style.clone()))
        .collect::<Result<Vec<_>, _>>()?;

    // One auto column containing all labels so width is the widest label.
    let root = tree.new_with_children(
        Style {
            display: Display::Grid,
            grid_template_columns: vec![auto()],
            ..Default::default()
        },
        &children,
    )?;

    Ok(render::compute_layout(&mut tree, root, measurer)?.width)
}

impl CandidateList {
    pub(crate) fn window_register_class(hinst: HINSTANCE) {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_IME,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinst,
            hCursor: unsafe { LoadCursorW(None, IDC_ARROW).unwrap_or_default() },
            lpszMenuName: PCWSTR::null(),
            lpszClassName: w!("ChewingCandidateListWindow"),
            ..Default::default()
        };
        unsafe { RegisterClassExW(&wc) };
    }
    pub(crate) fn new(parent: HWND, thread_mgr: ITfThreadMgr) -> Result<ComObject<CandidateList>> {
        let ui_manager: ITfUIElementMgr = thread_mgr.cast()?;
        let inner = Rc::new(CandidateListInner {
            model: RefCell::new(Model::default()),
            view: RefCell::new(View::Dummy),
            text_top: Cell::new(None),
        });
        let candidate_list = CandidateList {
            thread_mgr,
            element_id: Cell::new(0),
            parent,
            inner,
            position: Cell::default(),
            ended: Cell::new(false),
            placed: Cell::new(false),
        }
        .into_object();
        let mut should_show = TRUE;
        let mut ui_element_id = 0;
        let ui_element: ITfUIElement = candidate_list.cast()?;
        unsafe {
            ui_manager.BeginUIElement(&ui_element, &mut should_show, &mut ui_element_id)?;
            candidate_list.set_element_id(ui_element_id);
            candidate_list.Show(should_show)?;
        }
        Ok(candidate_list)
    }
    pub(crate) fn end_ui_element(&self) {
        self.ended.set(true);
        let Ok(ui_manager) = self.thread_mgr.cast::<ITfUIElementMgr>() else {
            error!("unable to cast thread manager to ITfUIElementMgr");
            return;
        };
        unsafe {
            if let Err(error) = ui_manager.EndUIElement(self.element_id.get()) {
                error!("Error calling EndUIElement on CandidateList: {error}");
            }
        }
    }
    fn set_element_id(&self, id: u32) {
        self.element_id.set(id);
    }
    fn update_ui_element(&self) {
        let Ok(ui_manager) = self.thread_mgr.cast::<ITfUIElementMgr>() else {
            error!("unable to cast thread manager to ITfUIElementMgr");
            return;
        };
        unsafe {
            if let Err(error) = ui_manager.UpdateUIElement(self.element_id.get()) {
                error!("Error calling UpdateUIElement on CandidateList: {error}");
            }
        }
    }
    pub(crate) fn set_model(&self, model: Model) {
        *self.inner.model.borrow_mut() = model;
        self.update_ui_element();
    }
    pub(crate) fn filter_key_event(&self, ksym: Keysym) -> FilterKeyResult {
        let mut res = FilterKeyResult::NotHandled;
        {
            let mut model = self.inner.model.borrow_mut();
            let old_sel = model.current_sel;
            let uiless_mode = self.inner.view.borrow().window().is_none();
            if uiless_mode {
                match ksym {
                    SYM_DOWN | SYM_RIGHT => {
                        model.current_sel = model
                            .current_sel
                            .saturating_add(1)
                            .clamp(0, model.items.len() - 1);
                    }
                    SYM_UP | SYM_LEFT => {
                        model.current_sel = model.current_sel.saturating_sub(1);
                    }
                    SYM_RETURN => {
                        res = FilterKeyResult::HandledCommit;
                    }
                    _ => res = FilterKeyResult::NotHandled,
                }
            } else {
                let cand_per_row = model.cand_per_row as usize;
                match ksym {
                    SYM_UP => {
                        if model.current_sel >= cand_per_row {
                            model.current_sel -= cand_per_row;
                        }
                    }
                    SYM_DOWN => {
                        if model.current_sel + cand_per_row < model.items.len() {
                            model.current_sel += cand_per_row;
                        }
                    }
                    SYM_LEFT => {
                        if cand_per_row > 1 {
                            model.current_sel = model.current_sel.saturating_sub(1);
                        }
                    }
                    SYM_RIGHT => {
                        if cand_per_row > 1 {
                            model.current_sel = model
                                .current_sel
                                .saturating_add(1)
                                .clamp(0, model.items.len() - 1);
                        }
                    }
                    SYM_RETURN => {
                        res = FilterKeyResult::HandledCommit;
                    }
                    _ => res = FilterKeyResult::NotHandled,
                }
            }

            if model.current_sel != old_sel {
                res = FilterKeyResult::Handled;
            }
        }
        self.update_ui_element();
        res
    }
    pub(crate) fn current_sel(&self) -> usize {
        self.inner.model.borrow().current_sel
    }
    pub(crate) fn current_phrase(&self) -> String {
        let sel = self.current_sel();
        self.inner.model.borrow().items[sel].clone()
    }
    /// 移到 `text` 的下方，放不下時移到上方。已經結束顯示時不做事。
    pub(crate) fn follow(&self, text: RECT) {
        self.inner.text_top.set(Some(text.top));
        self.position.set((text.left, text.bottom));
        self.resize();
    }
    /// 移到 `text` 的下方並顯示。已經結束顯示時不做事。
    pub(crate) fn reveal(&self, text: RECT) {
        if !self.ended.get() {
            self.placed.set(true);
            self.follow(text);
            self.show();
        }
    }
    /// 使用者是否看得到內容。沒有視窗時由程式自己顯示，視為看得到。
    pub(crate) fn is_visible(&self) -> bool {
        !self.ended.get() && (self.placed.get() || self.inner.view.borrow().window().is_none())
    }
    /// 位置不變，依目前的內容調整大小。
    pub(crate) fn resize(&self) {
        if !self.ended.get() {
            let (x, y) = self.position.get();
            self.set_position(x, y);
            // HACK set position again to use correct DPI setting
            self.set_position(x, y);
        }
    }
    pub(crate) fn set_position(&self, x: i32, y: i32) {
        let view = self.inner.view.borrow();
        if let Some(window) = view.window() {
            window.set_position(x, y);
        }
    }
    pub(crate) fn show(&self) {
        if let Some(window) = self.inner.view.borrow().window() {
            window.refresh();
            window.show();
        }
    }
    pub(crate) fn hide(&self) {
        if let Some(window) = self.inner.view.borrow().window() {
            window.hide();
        }
    }
}

impl ITfUIElement_Impl for CandidateList_Impl {
    fn GetDescription(&self) -> WindowsResult<BSTR> {
        Ok(BSTR::from("Candidate List"))
    }

    fn GetGUID(&self) -> WindowsResult<GUID> {
        Ok(GUID::from_u128(0x4b7f55c3_2ae5_4077_a1c0_d17c5cb3c88a))
    }

    fn Show(&self, show: BOOL) -> WindowsResult<()> {
        if show.as_bool() {
            let inner = Rc::downgrade(&self.inner);
            let view = View::rendered(self.parent, inner).map_err(|_| E_FAIL)?;
            self.inner.view.replace(view);
            self.show();
        } else {
            self.inner.view.replace(View::Dummy);
        }
        Ok(())
    }

    fn IsShown(&self) -> WindowsResult<BOOL> {
        Ok(self.inner.view.borrow().window().is_some().into())
    }
}

impl ITfCandidateListUIElement_Impl for CandidateList_Impl {
    fn GetUpdatedFlags(&self) -> WindowsResult<u32> {
        Ok(TF_CLUIE_DOCUMENTMGR
            | TF_CLUIE_COUNT
            | TF_CLUIE_SELECTION
            | TF_CLUIE_STRING
            | TF_CLUIE_PAGEINDEX
            | TF_CLUIE_CURRENTPAGE)
    }

    fn GetDocumentMgr(&self) -> WindowsResult<ITfDocumentMgr> {
        unsafe { self.thread_mgr.GetFocus() }
    }

    fn GetCount(&self) -> WindowsResult<u32> {
        let model = self.inner.model.borrow();
        Ok(model.items.len() as u32)
    }

    fn GetSelection(&self) -> WindowsResult<u32> {
        let model = self.inner.model.borrow();
        Ok(model.current_sel as u32)
    }

    fn GetString(&self, uindex: u32) -> WindowsResult<BSTR> {
        let model = self.inner.model.borrow();
        if uindex as usize >= model.items.len() {
            return Err(E_INVALIDARG.into());
        }
        Ok(BSTR::from(model.items[uindex as usize].clone()))
    }

    fn GetPageIndex(
        &self,
        _pindex: *mut u32,
        _usize: u32,
        pupagecnt: *mut u32,
    ) -> WindowsResult<()> {
        unsafe {
            *pupagecnt = 1; // Assuming single page for simplicity
        }
        Ok(())
    }

    fn SetPageIndex(&self, _pindex: *const u32, _upagecnt: u32) -> WindowsResult<()> {
        Ok(())
    }

    fn GetCurrentPage(&self) -> WindowsResult<u32> {
        Ok(0) // Assuming single page for simplicity
    }
}

#[cfg(test)]
mod tests {
    use super::{cell_of, wrap_sentence};

    #[test]
    fn wrap_sentence_by_grapheme() {
        let text = |n: usize| "字".repeat(n);
        assert_eq!(text(24), wrap_sentence(&text(24), 24));
        assert_eq!(format!("{}\n字", text(24)), wrap_sentence(&text(25), 24));
        assert_eq!("", wrap_sentence("", 24));
        assert_eq!("𠊎𠊎\n𠊎", wrap_sentence("𠊎𠊎𠊎", 2));
    }

    #[test]
    fn layout_places_sentence_on_its_own_row() {
        assert_eq!((0, 0), cell_of(0, 3, true));
        assert_eq!((1, 0), cell_of(1, 3, true));
        assert_eq!((2, 0), cell_of(4, 3, true));
        assert_eq!((1, 1), cell_of(4, 3, false));
    }
}

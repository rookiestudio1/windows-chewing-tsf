// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (c) 2026 Kan-Ru Chen

//! 預測下個字的前文與按鍵邏輯。預測時已經沒有組字內容，所以與編輯器的狀態分開。

use chewing::input::KeyboardEvent;
use chewing::input::keysym::{SYM_DOWN, SYM_ESC, SYM_LEFT, SYM_RETURN, SYM_RIGHT, SYM_UP};

/// 最多列出幾個預測。
pub(super) const MAX_PREDICTIONS: usize = 5;

/// 前文最多保留幾個字，與 `Editor::predict_next` 往前看的字數相同。
const CONTEXT_CHARS: usize = 3;

/// 按鍵的處理結果。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum PredictKey {
    /// 與預測無關，照沒有預測時的方式處理。
    Pass,
    /// 反白改變了，要重畫。
    Redraw,
    /// 使用者關閉了預測。
    Close,
    /// 接上這個文字，尚未轉換成簡體。
    Accept(String),
}

#[derive(Debug, Default)]
pub(super) struct Predictor {
    /// 連續送出的文字中，結尾連續的漢字。一律是正體。
    context: String,
    items: Vec<String>,
    /// 按 ↓ 進入後才有反白。
    selected: Option<usize>,
    /// 目前這個按鍵有送出文字。
    sent: bool,
}

fn is_han(ch: char) -> bool {
    matches!(ch, '\u{3400}'..='\u{4DBF}' | '\u{4E00}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..='\u{3FFFF}')
}

impl Predictor {
    /// 記住送出的正體文字。
    pub(super) fn remember(&mut self, committed: &str) {
        self.sent = true;
        self.context.push_str(committed);
        let start = self
            .context
            .char_indices()
            .rev()
            .take_while(|(_, ch)| is_han(*ch))
            .take(CONTEXT_CHARS)
            .last()
            .map_or(self.context.len(), |(at, _)| at);
        self.context.drain(..start);
    }
    /// 開始處理一個與預測無關的按鍵。
    pub(super) fn begin_key(&mut self) {
        self.sent = false;
        self.close();
    }
    /// 按鍵處理完後，之後送出的文字是否仍然接續前文。
    ///
    /// 沒有送出文字又不在組字（例如取消了組字）時已經不再追蹤游標，不知道使用者會不會移到別處。
    pub(super) fn continues(&self, composing: bool) -> bool {
        self.sent || composing
    }
    pub(super) fn context(&self) -> &str {
        &self.context
    }
    /// 列出新的預測，還沒進入。
    pub(super) fn show(&mut self, items: Vec<String>) {
        self.items = items;
        self.selected = None;
    }
    pub(super) fn items(&self) -> &[String] {
        &self.items
    }
    pub(super) fn selected(&self) -> Option<usize> {
        self.selected
    }
    /// 這個鍵是不是用來操作預測的。不改變狀態。
    pub(super) fn handles(&self, evt: &KeyboardEvent) -> bool {
        if self.items.is_empty() || evt.has_modifiers() {
            return false;
        }
        match evt.ksym {
            SYM_DOWN => true,
            SYM_UP | SYM_LEFT | SYM_RIGHT | SYM_RETURN | SYM_ESC => self.selected.is_some(),
            _ => false,
        }
    }
    /// 處理按鍵，`per_row` 為視窗每列的個數。與預測無關的按鍵會關閉預測。
    pub(super) fn press(&mut self, evt: &KeyboardEvent, per_row: usize) -> PredictKey {
        if !self.handles(evt) {
            self.close();
            return PredictKey::Pass;
        }
        let Some(at) = self.selected else {
            self.selected = Some(0);
            return PredictKey::Redraw;
        };
        let per_row = per_row.max(1);
        let last = self.items.len() - 1;
        self.selected = match evt.ksym {
            SYM_RETURN => {
                let text = self.items.swap_remove(at);
                self.close();
                return PredictKey::Accept(text);
            }
            SYM_ESC => {
                self.close();
                return PredictKey::Close;
            }
            SYM_LEFT => Some(at.saturating_sub(1)),
            SYM_RIGHT => Some((at + 1).min(last)),
            // 在第一列往上就離開
            SYM_UP => at.checked_sub(per_row),
            _ if at + per_row <= last => Some(at + per_row),
            _ => Some(at),
        };
        PredictKey::Redraw
    }
    /// 關閉預測，保留前文。
    pub(super) fn close(&mut self) {
        self.items.clear();
        self.selected = None;
    }
    /// 關閉預測，而且不再接續先前送出的文字。
    pub(super) fn forget(&mut self) {
        self.close();
        self.context.clear();
    }
}

#[cfg(test)]
mod tests {
    use chewing::input::keysym::{
        Keysym, SYM_BACKSPACE, SYM_DOWN, SYM_ESC, SYM_LEFT, SYM_RETURN, SYM_RIGHT, SYM_SPACE,
        SYM_UP,
    };
    use chewing::input::{KeyState, KeyboardEvent};

    use super::{PredictKey, Predictor};

    fn shown() -> Predictor {
        let mut predictor = Predictor::default();
        predictor.remember("去吃晚");
        predictor.show(["餐", "飯", "上"].map(String::from).to_vec());
        predictor
    }

    fn key(ksym: Keysym) -> KeyboardEvent {
        KeyboardEvent::builder().ksym(ksym).build()
    }

    fn press(predictor: &mut Predictor, ksym: Keysym) -> PredictKey {
        predictor.press(&key(ksym), 5)
    }

    #[test]
    fn enter_before_entering_passes() {
        for ksym in [SYM_RETURN, SYM_SPACE, SYM_ESC, SYM_UP, SYM_LEFT, SYM_RIGHT] {
            let mut predictor = shown();
            assert!(!predictor.handles(&key(ksym)), "{ksym:?}");
            assert_eq!(PredictKey::Pass, press(&mut predictor, ksym));
            assert!(predictor.items().is_empty());
        }
    }

    #[test]
    fn down_enters_then_enter_accepts() {
        let mut predictor = shown();
        assert_eq!(None, predictor.selected());
        assert!(predictor.handles(&key(SYM_DOWN)));
        assert_eq!(None, predictor.selected(), "handles 不可改變狀態");
        assert_eq!(PredictKey::Redraw, press(&mut predictor, SYM_DOWN));
        assert_eq!(Some(0), predictor.selected());
        assert_eq!(PredictKey::Redraw, press(&mut predictor, SYM_RIGHT));
        assert_eq!(Some(1), predictor.selected());
        assert!(predictor.handles(&key(SYM_RETURN)));
        assert_eq!(
            PredictKey::Accept("飯".into()),
            press(&mut predictor, SYM_RETURN)
        );
        assert!(predictor.items().is_empty());
        assert_eq!(None, predictor.selected());
    }

    #[test]
    fn other_keys_dismiss_and_pass() {
        for entered in [false, true] {
            for ksym in [Keysym::from('1'), Keysym::from('j'), SYM_BACKSPACE] {
                let mut predictor = shown();
                if entered {
                    press(&mut predictor, SYM_DOWN);
                }
                assert!(!predictor.handles(&key(ksym)));
                assert_eq!(PredictKey::Pass, press(&mut predictor, ksym));
                assert!(predictor.items().is_empty());
            }
        }
    }

    #[test]
    fn modified_down_passes() {
        let shift = KeyboardEvent::builder().ksym(SYM_DOWN).shift().build();
        let control = KeyboardEvent::builder().ksym(SYM_DOWN).control().build();
        for evt in [shift, control] {
            assert_eq!(PredictKey::Pass, shown().press(&evt, 5));
        }
        // NumLock 亮著時方向鍵仍然有效
        let num_lock = KeyboardEvent::builder()
            .ksym(SYM_DOWN)
            .num_lock_if(true)
            .build();
        assert!(num_lock.is_state_on(KeyState::NumLock));
        assert_eq!(PredictKey::Redraw, shown().press(&num_lock, 5));
    }

    #[test]
    fn nothing_shown_handles_nothing() {
        let mut predictor = Predictor::default();
        assert!(!predictor.handles(&key(SYM_DOWN)));
        assert_eq!(PredictKey::Pass, press(&mut predictor, SYM_DOWN));
    }

    #[test]
    fn up_on_first_row_leaves() {
        let mut predictor = shown();
        press(&mut predictor, SYM_DOWN);
        press(&mut predictor, SYM_RIGHT);
        assert_eq!(PredictKey::Redraw, press(&mut predictor, SYM_UP));
        assert_eq!(None, predictor.selected());
        assert_eq!(["餐", "飯", "上"], predictor.items());
    }

    #[test]
    fn moves_stay_in_range() {
        let mut predictor = shown();
        let mut go = |ksym| {
            predictor.press(&key(ksym), 2);
            predictor.selected()
        };
        assert_eq!(Some(0), go(SYM_DOWN));
        assert_eq!(Some(0), go(SYM_LEFT));
        assert_eq!(Some(2), go(SYM_DOWN));
        assert_eq!(Some(2), go(SYM_DOWN));
        assert_eq!(Some(2), go(SYM_RIGHT));
        assert_eq!(Some(0), go(SYM_UP));
    }

    #[test]
    fn esc_closes() {
        let mut predictor = shown();
        press(&mut predictor, SYM_DOWN);
        assert_eq!(PredictKey::Close, press(&mut predictor, SYM_ESC));
        assert!(predictor.items().is_empty());
        assert_eq!("去吃晚", predictor.context());
    }

    #[test]
    fn context_keeps_last_three_han() {
        let mut predictor = Predictor::default();
        predictor.remember("要去");
        predictor.remember("吃晚");
        assert_eq!("去吃晚", predictor.context());
        predictor.remember("好，");
        assert_eq!("", predictor.context());
        predictor.remember("abc天氣");
        assert_eq!("天氣", predictor.context());
    }

    #[test]
    fn cancelled_composition_does_not_continue() {
        let mut predictor = shown();
        predictor.begin_key();
        assert!(predictor.items().is_empty());
        assert!(predictor.continues(true), "正在輸入注音");
        predictor.begin_key();
        assert!(!predictor.continues(false), "取消了組字");
        predictor.begin_key();
        predictor.remember("晚");
        assert!(predictor.continues(false), "送出了文字");
    }

    #[test]
    fn forget_clears_everything() {
        let mut predictor = shown();
        predictor.forget();
        assert_eq!("", predictor.context());
        assert!(predictor.items().is_empty());
    }

    #[test]
    fn context_stays_traditional() {
        let mut predictor = Predictor::default();
        predictor.remember("電腦");
        predictor.show(vec!["軟體".into()]);
        press(&mut predictor, SYM_DOWN);
        let PredictKey::Accept(text) = press(&mut predictor, SYM_RETURN) else {
            panic!("應該接上預測");
        };
        predictor.remember(&text);
        assert_eq!("腦軟體", predictor.context());
    }
}

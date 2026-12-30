// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (c) 2026 Kan-Ru Chen

//! 由編輯器的狀態產生組字區的內容。

use chewing::editor::{ConversionEngineKind, Editor, EditorOptions, InstantView};
use chewing::input::{
    KeyState, KeyboardEvent,
    keysym::{SYM_LEFT, SYM_RIGHT},
};
use chewing_tip_core::config::ChewingTsfConfig;
use zhconv::{Variant, zhconv};

use super::chewing::CompositionString;

/// Shift＋字母是否直接交給編輯器，與後面的按鍵一起判斷是不是英文字。
///
/// 其他情況由前端暫時切換成英文模式，字母會立即成為固定的內容。
pub(super) fn keeps_shift_letter(editor: &Editor, evt: &KeyboardEvent) -> bool {
    evt.is_state_on(KeyState::Shift)
        && !evt.is_state_on(KeyState::Control)
        && !evt.is_state_on(KeyState::Alt)
        && evt.ksym.is_atoz()
        && !editor.is_selecting()
        && editor.accepts_english_letters()
}

/// 是否為修改句子中間的按鍵。只在即時候選模式有內容時由編輯器處理，其他時候屬於應用程式。
pub(super) fn is_edit_key(editor: &Editor, evt: &KeyboardEvent) -> bool {
    evt.is_state_on(KeyState::Control)
        && !evt.is_state_on(KeyState::Shift)
        && !evt.is_state_on(KeyState::Alt)
        && matches!(evt.ksym, SYM_LEFT | SYM_RIGHT)
        && !editor.is_selecting()
        && editor
            .instant_view()
            .is_some_and(|view| !view.preedit.is_empty())
}

/// 設定與鍵盤對應的轉換引擎。
///
/// 即時候選只能搭配可省略聲調的引擎，開啟時不使用 `conv_engine`。
pub(super) fn engine_kind(cfg: &ChewingTsfConfig, supports_toneless: bool) -> ConversionEngineKind {
    if cfg.instant_candidates && supports_toneless {
        return ConversionEngineKind::FuzzyChewingEngine;
    }
    match cfg.conv_engine {
        0 => ConversionEngineKind::SimpleEngine,
        2 => ConversionEngineKind::FuzzyChewingEngine,
        _ => ConversionEngineKind::ChewingEngine,
    }
}

/// 候選視窗的排列。設定檔可能有不合理的值，至少為 1。
pub(super) fn apply_layout_options(opt: &mut EditorOptions, cfg: &ChewingTsfConfig) {
    opt.candidates_per_page = cfg.cand_per_page.max(1) as usize;
    opt.candidates_per_row = cfg.cand_per_row.max(1) as usize;
}

/// 目前的組字區內容，`commit` 為空。
pub(super) fn render_preedit(editor: &Editor) -> CompositionString {
    match editor.instant_view() {
        Some(view) => render_instant(view),
        None => render_normal(editor),
    }
}

/// 組字被中斷時，應該取代組字區注音的文字。
///
/// 一般模式的組字區本來就是國字，不需要取代，回傳 `None`。
pub(super) fn interrupted_text(editor: &Editor, simplified: bool) -> Option<String> {
    let text = editor.instant_final_text()?;
    Some(if simplified {
        zhconv(&text, Variant::ZhHans)
    } else {
        text
    })
}

/// TSF 的位置以 UTF-16 單位計算，罕用字佔兩個單位。
pub(super) fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// 已確認的文字與未確認的注音各一段。位置以 UTF-16 單位計算。
fn render_instant(view: InstantView) -> CompositionString {
    let confirmed = utf16_len(&view.preedit[..view.confirmed_len]);
    let cursor = utf16_len(&view.preedit);
    let segments = [(0, confirmed), (confirmed, cursor)]
        .into_iter()
        .filter(|(start, end)| start < end)
        .collect();
    CompositionString {
        commit: String::new(),
        preedit: view.preedit,
        segments,
        cursor,
        first_attribute: usize::from(confirmed == 0),
        anchor: None,
    }
}

fn render_normal(editor: &Editor) -> CompositionString {
    let mut preedit = String::new();
    let mut segments = vec![];
    let cursor = editor.cursor();
    let bopomofo = editor.syllable_buffer_display();
    let bopomofo_len = bopomofo.chars().count();
    let mut need_push_bopomofo = !bopomofo.is_empty();

    for it in editor.intervals() {
        if (it.start <= cursor && it.end >= cursor) && need_push_bopomofo {
            // Bopomofo splits the segment
            let head_len = cursor - it.start;
            preedit.extend(it.text.chars().take(head_len));
            preedit.push_str(&bopomofo);
            preedit.extend(it.text.chars().skip(head_len));
            if cursor == it.start {
                segments.push((cursor, cursor + bopomofo_len));
                segments.push((it.start + bopomofo_len, it.end + bopomofo_len));
            } else if cursor == it.end {
                segments.push((it.start, it.end));
                segments.push((cursor, cursor + bopomofo_len));
            } else {
                segments.push((it.start, cursor));
                segments.push((cursor, cursor + bopomofo_len));
                segments.push((cursor + bopomofo_len, it.end));
            }
            need_push_bopomofo = false;
        } else {
            preedit.push_str(&it.text);
            if it.start > cursor && !bopomofo.is_empty() {
                segments.push((it.start + bopomofo_len, it.end + bopomofo_len));
            } else {
                segments.push((it.start, it.end));
            }
        }
    }
    if need_push_bopomofo {
        segments.push((0, bopomofo_len));
        preedit.push_str(&bopomofo);
    }
    CompositionString {
        commit: String::new(),
        preedit,
        segments,
        cursor,
        first_attribute: 0,
        anchor: None,
    }
}

#[cfg(test)]
mod tests {
    use chewing::{
        dictionary::StringTable,
        editor::{
            ConversionEngineKind, Editor, EditorBuilder, EditorOptions, SymbolSelector,
            zhuyin_layout::KeyboardLayoutCompat,
        },
        input::{
            KeyboardEvent,
            keymap::{QWERTY_MAP, map_ascii},
            keysym::{Keysym, SYM_LEFT, SYM_RETURN, SYM_RIGHT, SYM_UP},
        },
        user::UserDict,
        zhuyin::Syllable,
    };
    use chewing_tip_core::config::{ChewingTsfConfig, SUPPORTED_KEYBOARD_LAYOUTS};

    use super::super::chewing::syl_editor_from_kbtype;
    use super::{
        apply_layout_options, engine_kind, interrupted_text, is_edit_key, keeps_shift_letter,
        render_preedit, utf16_len,
    };

    const WORDS: &[(&str, &str)] = &[
        ("你好", "ㄋㄧˇ ㄏㄠˇ"),
        ("你", "ㄋㄧˇ"),
        ("好", "ㄏㄠˇ"),
        ("中國", "ㄓㄨㄥ ㄍㄨㄛˊ"),
        ("中", "ㄓㄨㄥ"),
        ("國", "ㄍㄨㄛˊ"),
        ("人", "ㄖㄣˊ"),
        ("𠊎", "ㄞˊ"),
        ("一", "ㄧ"),
    ];

    fn editor(instant: bool) -> Editor {
        let mut string_table = StringTable::new();
        let mut dict = UserDict::new();
        for (word, zhuyin) in WORDS {
            let syllables: Vec<Syllable> =
                zhuyin.split(' ').map(|syl| syl.parse().unwrap()).collect();
            dict.insert(&syllables, string_table.intern(word));
        }
        let mut editor = EditorBuilder::new()
            .string_table(string_table)
            .user_dict(dict)
            .symbol_selector(SymbolSelector::new("…\n※\n".as_bytes()).unwrap())
            .build();
        editor.set_editor_options(|opt| {
            opt.instant_candidates = instant;
            opt.conversion_engine = if instant {
                ConversionEngineKind::FuzzyChewingEngine
            } else {
                ConversionEngineKind::ChewingEngine
            };
        });
        editor
    }

    fn type_keys(editor: &mut Editor, keys: &str) {
        for key in keys.bytes() {
            editor.process_keyevent(map_ascii(&QWERTY_MAP, key));
        }
    }

    fn press(editor: &mut Editor, ksym: Keysym) {
        editor.process_keyevent(KeyboardEvent::builder().ksym(ksym).build());
    }

    /// 選取開頭的詞並確認。
    fn confirm(editor: &mut Editor, word: &str) {
        for _ in 0..20 {
            let view = editor.instant_view().unwrap();
            if view.items[view.highlighted] == word {
                press(editor, SYM_RETURN);
                return;
            }
            press(editor, SYM_RIGHT);
        }
        panic!("找不到候選「{word}」");
    }

    #[test]
    fn normal_mode_is_unchanged() {
        for (moves, preedit, segments, cursor) in [
            (0, "你好ㄋ", vec![(0, 2), (2, 3)], 2),
            // 中間的最後一段沿用原本的算法
            (1, "你ㄋ好", vec![(0, 1), (1, 2), (2, 2)], 1),
            (2, "ㄋ你好", vec![(0, 1), (1, 3)], 0),
        ] {
            let mut ed = editor(false);
            type_keys(&mut ed, "su3cl3");
            for _ in 0..moves {
                press(&mut ed, SYM_LEFT);
            }
            type_keys(&mut ed, "s");
            let shown = render_preedit(&ed);
            assert_eq!(preedit, shown.preedit);
            assert_eq!(segments, shown.segments);
            assert_eq!(cursor, shown.cursor);
            assert_eq!("", shown.commit);
        }
    }

    #[test]
    fn instant_segments() {
        let mut ed = editor(true);
        type_keys(&mut ed, "5eb");
        let shown = render_preedit(&ed);
        assert_eq!("ㄓ ㄍ ㄖ", shown.preedit);
        assert_eq!(vec![(0, 5)], shown.segments);
        assert_eq!((1, 5), (shown.first_attribute, shown.cursor));
        confirm(&mut ed, "中國");
        let shown = render_preedit(&ed);
        assert_eq!("中國ㄖ", shown.preedit);
        assert_eq!(vec![(0, 2), (2, 3)], shown.segments);
        assert_eq!((0, 3), (shown.first_attribute, shown.cursor));
    }

    #[test]
    fn offsets_are_utf16_units() {
        let mut ed = editor(true);
        type_keys(&mut ed, "96b");
        confirm(&mut ed, "𠊎");
        let shown = render_preedit(&ed);
        assert_eq!("𠊎ㄖ", shown.preedit);
        assert_eq!(vec![(0, 2), (2, 3)], shown.segments);
        assert_eq!(3, shown.cursor);
    }

    #[test]
    fn engine_selection() {
        use ConversionEngineKind::*;
        let expected = [
            SimpleEngine,
            ChewingEngine,
            FuzzyChewingEngine,
            ChewingEngine,
        ];
        for (conv_engine, normal) in (0..).zip(expected) {
            for instant_candidates in [false, true] {
                for supported in [false, true] {
                    let cfg = ChewingTsfConfig {
                        conv_engine,
                        instant_candidates,
                        ..Default::default()
                    };
                    let want = if instant_candidates && supported {
                        FuzzyChewingEngine
                    } else {
                        normal
                    };
                    assert_eq!(want, engine_kind(&cfg, supported));
                }
            }
        }
    }

    #[test]
    fn every_keyboard_supports_instant_candidates() {
        for layout in SUPPORTED_KEYBOARD_LAYOUTS {
            let kbtype = KeyboardLayoutCompat::try_from(layout as u8).unwrap();
            assert!(
                syl_editor_from_kbtype(kbtype).supports_toneless(),
                "鍵盤 {layout}"
            );
        }
    }

    #[test]
    fn layout_options_are_at_least_one() {
        for (value, want) in [(0, 1), (-1, 1), (7, 7)] {
            let cfg = ChewingTsfConfig {
                cand_per_page: value,
                cand_per_row: value,
                ..Default::default()
            };
            let mut opt = EditorOptions::default();
            apply_layout_options(&mut opt, &cfg);
            assert_eq!(want, opt.candidates_per_page);
            assert_eq!(want, opt.candidates_per_row);
        }
    }

    #[test]
    fn interrupted_text_uses_best_sentence() {
        let mut ed = editor(true);
        type_keys(&mut ed, "5eb");
        let sentence = ed.instant_view().unwrap().items[0].clone();
        assert_eq!(3, sentence.chars().count());
        assert_eq!(Some(sentence), interrupted_text(&ed, false));
        confirm(&mut ed, "中國");
        assert_eq!(Some("中國人".to_owned()), interrupted_text(&ed, false));
        assert_eq!(Some("中国人".to_owned()), interrupted_text(&ed, true));
    }

    #[test]
    fn normal_mode_writes_nothing() {
        let mut ed = editor(false);
        type_keys(&mut ed, "su3cl3s");
        assert_eq!(None, interrupted_text(&ed, false));
    }

    #[test]
    fn cleared_editor_writes_nothing() {
        let mut ed = editor(true);
        type_keys(&mut ed, "5eb");
        ed.clear();
        assert_eq!(None, interrupted_text(&ed, false));
    }

    #[test]
    fn committed_length_is_in_utf16_units() {
        assert_eq!(0, utf16_len(""));
        assert_eq!(2, utf16_len("中國"));
        assert_eq!(3, utf16_len("𠊎人"));
    }

    #[test]
    fn shift_letter_goes_to_editor_only_in_instant_mode() {
        let shift_c = map_ascii(&QWERTY_MAP, b'C');
        assert!(keeps_shift_letter(&editor(true), &shift_c));
        assert!(!keeps_shift_letter(&editor(false), &shift_c));
        for key in [b'c', b'!', b'5'] {
            let event = map_ascii(&QWERTY_MAP, key);
            assert!(!keeps_shift_letter(&editor(true), &event), "{key}");
        }
        let mut hsu = editor(true);
        hsu.set_syllable_editor(Box::new(chewing::editor::zhuyin_layout::Hsu::new()));
        assert!(!keeps_shift_letter(&hsu, &shift_c));
        let mut english = editor(true);
        english
            .set_editor_options(|opt| opt.language_mode = chewing::editor::LanguageMode::English);
        assert!(!keeps_shift_letter(&english, &shift_c));
    }

    #[test]
    fn ctrl_arrows_go_to_editor_while_composing() {
        let key = |ksym| KeyboardEvent::builder().ksym(ksym).control().build();
        let mut ed = editor(true);
        assert!(!is_edit_key(&ed, &key(SYM_LEFT)));
        type_keys(&mut ed, "5eb");
        assert!(is_edit_key(&ed, &key(SYM_LEFT)));
        assert!(is_edit_key(&ed, &key(SYM_RIGHT)));
        assert!(!is_edit_key(&ed, &key(SYM_UP)));
        assert!(!is_edit_key(&ed, &key(Keysym::from('c'))));
        let new = KeyboardEvent::builder;
        assert!(!is_edit_key(&ed, &new().ksym(SYM_LEFT).build()));
        assert!(!is_edit_key(
            &ed,
            &new().ksym(SYM_LEFT).control().shift().build()
        ));
        assert!(!is_edit_key(
            &ed,
            &new().ksym(SYM_LEFT).control().alt_if(true).build()
        ));

        let mut normal = editor(false);
        type_keys(&mut normal, "5eb");
        assert!(!is_edit_key(&normal, &key(SYM_LEFT)));
    }

    #[test]
    fn ctrl_arrows_are_not_taken_while_selecting_symbols() {
        let mut ed = editor(true);
        type_keys(&mut ed, "5eb`");
        assert!(ed.is_selecting());
        let left = KeyboardEvent::builder().ksym(SYM_LEFT).control().build();
        assert!(!is_edit_key(&ed, &left));
    }
}

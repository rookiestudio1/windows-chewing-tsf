# 即時候選模式 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 在 Windows 新酷音加入可開關的「即時候選」模式：組字區顯示注音，下方即時列出組字結果，方向鍵選、Enter 逐詞確認。

**Architecture:** libchewing 的 `Editor` 新增選項 `instant_candidates`。開啟時由新檔 `src/editor/instant.rs` 處理按鍵、候選清單、反白與確認，並以 `InstantView` 提供畫面內容；候選每次內容改變時只算一次，Enter 直接使用那份結果。windows-chewing-tsf 只負責顯示與視窗定位，設定程式負責開關。

**Tech Stack:** Rust 2024、`windows` 0.62、taffy／DirectWrite（候選視窗）、Tauri 2＋React（設定程式）、WiX 7。

**Spec:** `docs/superpowers/specs/2026-12-16-instant-candidates-design.md`

## Global Constraints

- 工作目錄：`E:\Works\rust_project\instant-candidates\` 下放三個並排的 worktree，`..\libchewing` 這類相對路徑才會正確。分支都叫 `feat/instant-candidates`：
  - `libchewing`：來自 `E:\Works\rust_project\libchewing` 的 `master`
  - `windows-chewing-tsf`：來自 `E:\Works\rust_project\windows-chewing-tsf` 的 `main`
  - `windows-chewing-preferences`：來自 `E:\Works\rust_project\windows-chewing-preferences` 的 `main`
- `E:\Works\rust_project\google-phase2` 是暫停中的第二階段，不可修改。
- 只在本機 commit，不 push。日後只能推 `rookie`，絕不推上游，也不開 PR。
- 這台電腦滿載時曾重開機並弄壞檔案：`CARGO_BUILD_JOBS=4`，同時執行的行程最多 3 個，大量編譯前先 commit。禁止使用 WSL。
- 程式碼註解使用繁體中文與台灣用詞。Rust 用 rustfmt 預設，PowerShell 與 TypeScript 縮排 2 格。只對新增的檔案跑 rustfmt。
- 選項關閉時，行為與現在完全相同，現有測試不可修改就要通過。
- 送出或確認的文字必須等於反白的候選文字，不可在按 Enter 時重新轉換。
- 打過的注音不可無聲消失。
- 這個模式不寫入自動學習紀錄。
- 不可修改與其他模式共用的解碼參數（`MAX_RECALL`、`KEEP_PER_SPAN` 等）。
- 任何記錄都不可包含注音、候選或文字內容（libchewing 既有的 debug 記錄除外）。
- Gboard 整理出的詞表（`<詞表目錄>`）不可放進 repo。
- tip 的恐慌會讓使用者的 App 當掉：新程式不可 `unwrap`／直接索引使用者可影響的值。要求編輯工作階段的規則沿用現有寫法，`DoEditSession` 內不可碰 `TextService::inner`。
- 安裝 MSI 會取代使用者正在使用的輸入法，而且需要系統管理員權限，一律由使用者確認後執行。

## Review Focus

1. 設定檔的 `cand_per_page` 或 `cand_per_row` 是 0 或負數：照 1 處理，不可除以零而讓 App 當掉。→ Task 2 `zero_sizes_do_not_panic`、Task 6 `layout_options_are_at_least_one`
2. 自訂的短打詞（字數與音節數不同）：候選與送出的都是完整的詞，後面的注音位置不會錯亂。→ Task 3 `abbreviation_is_committed_whole`
3. 打到一半用數字鍵盤輸入數字：未完成的注音保留，數字接在後面。→ Task 4 `keypad_digit_keeps_pending_zhuyin`
4. 打到一半切換成許氏鍵盤：不留下舊的候選或已確認的詞，之後照原本的模式打字。→ Task 4 `unsupported_layout_resets_to_normal_mode`
5. 已確認的詞含有罕用字（UTF-16 要兩個單位）：底線與視窗位置不可偏移。→ Task 6 `offsets_are_utf16_units`

## 檔案配置

| 檔案 | 責任 |
|---|---|
| `libchewing/src/editor/instant.rs`（新） | 即時候選的狀態、候選清單、反白移動、按鍵、確認、`InstantView` |
| `libchewing/src/editor/instant_tests.rs`（新） | 上述行為的整合測試 |
| `libchewing/src/editor/mod.rs` | 選項、切換到 `instant`、共用流程中的例外 |
| `libchewing/src/editor/{composition_editor,zhuyin_layout/*}.rs`、`src/conversion/mod.rs` | 取消選字、載回音節 |
| `libchewing/examples/instant_eval.rs`（新） | 準確度與速度量測 |
| `crates/chewing_tip_core/src/config.rs` | 設定 `instant_candidates` |
| `tip/src/text_service/preedit.rs`（新） | 由 `Editor` 產生組字區內容（原本在 `update_preedit` 內） |
| `tip/src/text_service/{chewing,edit_session}.rs`、`ui_elements/candidate_list.rs` | 接線、視窗版面與定位、中斷處理 |
| `windows-chewing-preferences/src/instant.ts`（新） | 哪些鍵盤支援 |

---

### Task 1: 工作環境與基礎操作

**Files:**
- Modify: `libchewing/src/conversion/mod.rs`、`src/editor/composition_editor.rs`、`src/editor/zhuyin_layout/{mod,standard,et,ginyieh,ibm}.rs`
- Test: 同檔的 `tests` 模組

**Interfaces:**
- Produces:
  - `Composition::remove_selections(&mut self, range: Range<usize>)`：移除與範圍重疊的選字
  - `CompositionEditor::remove_selections(&mut self, range: Range<usize>)`：轉呼叫
  - `SyllableEditor::load(&mut self, syl: Syllable) -> bool`：以 `syl` 取代目前內容。預設實作不改變內容並回傳 `false`；標準、倚天 41 鍵、精業、IBM 回傳 `true`

- [ ] **Step 1: 建立三個 worktree**（superpowers:using-git-worktrees）。`windows-chewing-preferences` 先執行 `git remote set-url --push origin disabled://do-not-push-to-upstream`，並在分支上設 `remote.pushDefault=rookie`。
- [ ] **Step 2: 把主資料夾中尚未提交的設計與本計畫移到 `windows-chewing-tsf` 的新分支**，commit `docs: add instant candidates design and plan`。`windows-chewing-tsf\build\installer` 不在版本控制內，Task 10 以 `-ComponentsDir` 指回主資料夾。
- [ ] **Step 3: 確認起點正常**：`cargo test --locked`（libchewing）、`cargo test --locked -p chewing_tip -p chewing_tip_core`（tsf）。Expected：全過；若有失敗先記錄並回報。
- [ ] **Step 4: 寫失敗的測試**
  - `conversion/mod.rs` `remove_selections_keeps_others`：5 個音節，選字範圍 `0..2`、`2..3`、`3..5`，`remove_selections(1..3)` 後只剩 `3..5`。
  - 四種鍵盤各一個 `load_then_remove_last`：`load("ㄊㄧㄢˊ")` 為 `true`，`remove_last()` 後 `read()` 為 `ㄊㄧㄢ`，再一次為 `ㄊㄧ`。
  - `hsu.rs` `load_is_not_supported`：回傳 `false` 且仍為空。
- [ ] **Step 5: 執行** `cargo test --locked load_ remove_selections`（分兩次），Expected：編譯失敗。
- [ ] **Step 6: 實作，測試通過。**
- [ ] **Step 7: Commit** `feat: allow restoring a syllable and removing selections`

---

### Task 2: 反白移動與候選清單

**Files:**
- Create: `libchewing/src/editor/instant.rs`、`libchewing/src/editor/instant_tests.rs`
- Modify: `libchewing/src/editor/mod.rs`（模組宣告、`EditorOptions`、`SharedState` 新欄位 `instant: InstantState`）

**Interfaces:**
- Produces（`instant.rs`）：

```rust
pub(crate) enum Move { Prev, Next, Up, Down, PageUp, PageDown, Home }

/// 反白移動。索引 0 為整句，1 起為開頭的詞，共 `words` 個。
pub(crate) fn step(current: usize, words: usize, per_page: usize, per_row: usize, mv: Move) -> usize;
/// 索引所在的頁，從 0 起。整句在第 0 頁。
pub(crate) fn page_of(index: usize, per_page: usize) -> usize;

#[derive(Debug, Default)]
pub(crate) struct InstantState {
  pub(crate) confirmed: Vec<Confirmed>,
  pub(crate) entries: Vec<Entry>,
  pub(crate) highlight: usize,
  // 另存上次計算時的組字區與未完成音節，內容沒變就不重算
}
/// 已確認的詞或符號，`span` 為在組字區中的位置。
#[derive(Debug, Clone)]
pub(crate) struct Confirmed { pub(crate) span: Range<usize>, pub(crate) text: String, pub(crate) is_symbol: bool }
/// 一個候選。`pieces` 為組成它的詞，位置相連，從第一個未確認的位置開始。
#[derive(Debug, Clone)]
pub(crate) struct Entry { pub(crate) text: String, pub(crate) pieces: Vec<(Range<usize>, String)> }

impl SharedState {
  pub(crate) fn instant_active(&self) -> bool;
  /// 內容有變時重新計算候選，並把反白移回第一個。
  pub(crate) fn refresh_instant(&mut self);
}
```

- Produces（`mod.rs`）：`EditorOptions::instant_candidates: bool`（預設 `false`）、`EditorOptions::candidates_per_row: usize`（預設 `3`）

`instant_active()` 三個條件都成立才為真：選項開啟、`syl.supports_toneless()`、引擎為 `FuzzyChewingEngine` 或 `GoogleEngine`。

`refresh_instant` 的算法：

1. 起點 `from` 為最後一個 `confirmed` 的 `span.end`，沒有就是 0。`from` 位置若是 `Symbol::Grapheme`，以 `is_symbol: true` 加入 `confirmed` 並往後移，重複到遇到音節或結尾。
2. 暫時的組字區 `full`：`com` 的副本；`syl` 不為空且 `is_known_syllable(syl.read())` 時再加上這個音節。
3. `from == full.len()` 時候選為空。
4. 整句：`self.conv.convert(ctx, &full)` 的第一筆，取 `src.start >= from` 的 `Interval` 作為 `pieces`。已確認的詞在 `full` 中有 `Manual` 選字，所以詞界不會跨過 `from`。
5. 開頭的詞：長度由 `min(連續音節數, SyllableVec::MAX_LEN)` 到 1，以 `FuzzyPartialPrefix` 查詢，經 `Decoder::rank` 排序。`prevs` 為最後一個非符號的已確認詞（`CompositeEntry { wid, hist_prob: NEG_INFINITY, corr: default, user_pref: None }`），沒有就是空的。文字與前面任何候選相同的略過。

- [ ] **Step 1: 寫失敗的測試**（`instant.rs` 的 `tests`）

```rust
#[test]
fn arrows_move_through_rows_and_pages() {
  // 整句一列；詞 11 個，每頁 6 個、每列 3 個：第一頁 1..=6，第二頁 7..=11
  let s = |cur, mv| step(cur, 11, 6, 3, mv);
  assert_eq!(1, s(0, Move::Down));
  assert_eq!(1, s(0, Move::Next));
  assert_eq!(0, s(0, Move::Prev));
  assert_eq!(0, s(2, Move::Up)); // 第一列往上回到整句
  assert_eq!(5, s(2, Move::Down));
  assert_eq!(8, s(5, Move::Down)); // 跨頁維持同一欄
  assert_eq!(5, s(8, Move::Up));
  assert_eq!(11, s(9, Move::Down)); // 最後一列只有兩個，停在最後一個
  assert_eq!(11, s(11, Move::Down));
  assert_eq!(11, s(11, Move::Next));
  assert_eq!(7, s(6, Move::Next));
  assert_eq!(7, s(3, Move::PageDown));
  assert_eq!(9, s(9, Move::PageDown)); // 已在最後一頁，不移動
  assert_eq!(0, s(9, Move::PageUp)); // 第一頁的第一個是整句
  assert_eq!(0, s(9, Move::Home));
  assert_eq!(0, page_of(6, 6));
  assert_eq!(1, page_of(7, 6));
}
```

  - `zero_sizes_do_not_panic`：`per_page`、`per_row` 為 0 時等同 1；`words` 為 0 時所有移動都回傳 0。

- [ ] **Step 2: 寫失敗的測試**（`instant_tests.rs`）。輔助函式 `instant_editor(entries, user_words)` 比照 `google_tests::google_editor`，改用 `FuzzyChewingEngine` 並開啟 `instant_candidates`。詞庫 `CHINA`：中國人（ㄓㄨㄥ ㄍㄨㄛˊ ㄖㄣˊ）、這個人（ㄓㄜˋ ㄍㄜ˙ ㄖㄣˊ）、中國、這個、中、國、這、個、人。這個任務直接設定 `com`、`syl` 後呼叫 `refresh_instant`：
  - `pending_syllable_is_included`：`com`＝ㄓ ㄍ，`syl`＝ㄖ。`entries` 的文字包含「中國人」「這個人」，且 `entries[0].pieces` 的最後結尾為 3。
  - `words_go_from_long_to_short_without_duplicates`：`entries[1..]` 的涵蓋長度不遞增，所有文字不重複。
  - `confirmed_word_is_excluded`：確認「中國」（`0..2`，並加上 `Manual` 選字）後，所有候選的 `pieces` 從 2 開始。
  - `unknown_pending_syllable_is_left_out`：`com`＝ㄓ ㄍ，`syl`＝ㄅㄥˊ（不在詞庫），整句結尾為 2。
  - `leading_symbol_is_confirmed`：`com`＝「，」ㄖ，`confirmed` 為「，」，候選從 1 開始。
  - `highlight_resets_only_when_content_changes`：反白設為 2，內容不變再呼叫仍為 2；`com` 加入音節後為 0。
- [ ] **Step 3: 執行** `cargo test --locked instant`，Expected：編譯失敗。
- [ ] **Step 4: 實作，測試通過。** 完整執行 `cargo test --locked`，Expected：全過。
- [ ] **Step 5: Commit** `feat(editor): compute instant candidates`

---

### Task 3: 打字、方向鍵、Enter 與畫面內容

**Files:**
- Modify: `libchewing/src/editor/{instant,mod}.rs`
- Test: `libchewing/src/editor/instant_tests.rs`

**Interfaces:**
- Consumes: Task 2 的全部
- Produces（公開 API）：

```rust
/// 即時候選模式的畫面內容。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstantView {
  /// 已確認的文字，加上以空格分隔的注音。
  pub preedit: String,
  /// `preedit` 中已確認部分的長度（位元組）。
  pub confirmed_len: usize,
  /// 目前這一頁的候選。`has_sentence` 為真時第 0 筆是整句。
  pub items: Vec<String>,
  pub has_sentence: bool,
  /// 反白在 `items` 中的位置。
  pub highlighted: usize,
  /// 從 0 起。
  pub page: usize,
  /// 沒有候選時為 0。
  pub total_pages: usize,
}
impl Editor {
  /// 模式沒有作用時回傳 `None`。選取符號期間 `items` 為空，`preedit` 照常提供。
  pub fn instant_view(&self) -> Option<InstantView>;
}
```

- Produces（內部）：`instant::next(shared: &mut SharedState, ev: KeyboardEvent) -> Option<Transition>`，回傳 `None` 代表交給原本的處理；`SharedState::confirm_instant(&mut self) -> EditorKeyBehavior`；測試輔助 `type_keys`、`press(ed, ksym) -> EditorKeyBehavior`、`highlight_text(ed) -> String`、`move_to(ed, text)`（以 → 移到指定文字，找不到就讓測試失敗）

規則：

- `Entering` 與 `EnteringSyllable` 的 `next` 開頭，若 `instant_active()` 就先呼叫 `instant::next`。組字區與 `syl` 都為空時，`instant::next` 直接回傳 `None`。
- 這個模式沒有自己的 `State`。`instant::next` 產生的轉換一律回到 `Entering`，未完成的音節只看 `shared.syl`。
- 判斷注音鍵：中文模式、`!ev.has_modifiers()`，且清空後的 `syl` 副本 `key_press` 結果不是 `KeyError`。切音使用 `google_key_press`。
- `KeyBehavior::Commit` 的音節在詞庫中才加入 `com` 並清空 `syl`，否則保留在 `syl` 並回傳 `Bell`。
- 空白鍵（無 Shift）：`syl` 不為空時使用 `finish_syllable()`，`None` 則 `Bell`；`syl` 為空時 `Absorb`，不做事。
- `confirm_instant`：反白的候選涵蓋 `com` 全部與未完成的音節時，`commit_buffer`＝已確認的文字＋候選文字，清空 `com`、`syl`、`instant`，回傳 `Commit`。否則每個 `piece` 以 `SelectionKind::Manual` 選取（先 `string_table.intern`），整個候選成為一筆 `Confirmed`，回傳 `Absorb`。候選為空但有已確認的內容、且 `syl` 為空時，送出已確認的文字；其餘情況回傳 `Bell`。
- Esc：清空 `com`、`syl`、`instant`，回傳 `Absorb`。Tab、End、Delete 與帶 Shift 的方向鍵：不做事，回傳 `Absorb`（帶 Shift 的方向鍵與不帶時相同）。
- `process_keyevent` 在這個模式下略過短打詞展開、`try_auto_commit`、`snapshot_corrections` 與 `snapshot`，改為最後呼叫一次 `refresh_instant()`。短打詞以候選文字直接處理，不改寫 `com`。

- [ ] **Step 1: 寫失敗的測試**

```rust
#[test]
fn initials_show_and_commit_china() {
  let mut ed = instant_editor(CHINA, &[]);
  type_keys(&mut ed, "5eb"); // ㄓㄍㄖ，不結束最後一個音節
  let view = ed.instant_view().unwrap();
  assert_eq!("ㄓ ㄍ ㄖ", view.preedit);
  assert_eq!(0, view.confirmed_len);
  assert!(view.has_sentence);
  let at = view.items.iter().position(|w| w == "中國人").unwrap();
  (0..at).for_each(|_| { press(&mut ed, SYM_RIGHT); });
  assert_eq!("中國人", highlight_text(&ed));
  assert_eq!(EditorKeyBehavior::Commit, press(&mut ed, SYM_RETURN));
  assert_eq!("中國人", ed.display_commit());
  assert_eq!("", ed.instant_view().unwrap().preedit);
}

#[test]
fn leading_word_is_confirmed_and_rest_continues() {
  let mut ed = instant_editor(CHINA, &[]);
  type_keys(&mut ed, "5eb");
  move_to(&mut ed, "中國");
  assert_eq!(EditorKeyBehavior::Absorb, press(&mut ed, SYM_RETURN));
  let view = ed.instant_view().unwrap();
  assert_eq!("中國ㄖ", view.preedit);
  assert_eq!("中國".len(), view.confirmed_len);
  assert_eq!("人", highlight_text(&ed));
  type_keys(&mut ed, "p6"); // ㄖ 還沒完成，可以接著打成 ㄖㄣˊ
  assert_eq!("中國ㄖㄣˊ", ed.instant_view().unwrap().preedit);
  press(&mut ed, SYM_RETURN);
  assert_eq!("中國人", ed.display_commit());
}
```

  - `every_candidate_commits_its_own_text`：對 `5eb` 的每一個候選（含跨頁）重新輸入、移動、按 Enter；送出的文字，或 `preedit` 中已確認的部分，等於反白的文字。
  - `impossible_syllable_is_not_dropped`：輸入 `vj`（ㄒㄨ），詞庫有 ㄒㄧㄚˋ ㄨˇ「下午」。`preedit` 為 `ㄒ ㄨ`，候選含「下午」。
  - `invalid_tail_is_kept`：詞庫加入「崩」（ㄅㄥ），沒有 ㄅㄥˊ。`5e` 後輸入 `1/6`，按下 `6` 時回傳 `Bell`，`preedit` 以 `ㄅㄥˊ` 結尾；第一次 Enter 只確認前面的詞並回傳 `Absorb`，第二次回傳 `Bell`，`preedit` 仍以 `ㄅㄥˊ` 結尾。
  - `space_ends_syllable_and_never_inserts_space`：`w `（ㄊ＋空白）再 `j`，得到 `ㄊ ㄨ`；連按兩次空白鍵 `preedit` 不變。
  - `digits_are_zhuyin_not_selection`：`5e` 後按 `1`，`preedit` 為 `ㄓ ㄍ ㄅ`。
  - `escape_clears_everything`：確認「中國」後按 Esc，`preedit` 為空，沒有送出文字。
  - `tab_end_delete_do_nothing`：三個鍵都回傳 `Absorb`，`InstantView` 不變。
  - `abbreviation_is_committed_whole`：自訂詞「中華民國」讀音 ㄓ ㄍ（兩個音節）。輸入 `5eb`，選它後 Enter，`preedit` 為 `中華民國ㄖ`，再 Enter 送出「中華民國人」。
  - `empty_editor_ignores_navigation`：沒有內容時方向鍵、Enter、Esc、倒退鍵都回傳 `Ignore`。
  - `disabled_option_has_no_view`：選項關閉、許氏鍵盤、`ChewingEngine` 三種情況 `instant_view()` 都是 `None`。
- [ ] **Step 2: 執行** `cargo test --locked instant`，Expected：編譯失敗。
- [ ] **Step 3: 實作，測試通過；完整執行 `cargo test --locked`**，Expected：全過，現有測試未修改。
- [ ] **Step 4: Commit** `feat(editor): type and confirm with instant candidates`

---

### Task 4: 倒退鍵、符號、中英切換、加詞與長句

**Files:**
- Modify: `libchewing/src/editor/{instant,mod}.rs`、`libchewing/NEWS`
- Test: `libchewing/src/editor/instant_tests.rs`

**Interfaces:**
- Produces（公開 API）：
  - `Editor::finish_entering_syllable(&mut self)`：結束未完成的音節。詞庫中有就加入 `com`，沒有就把注音符號逐一以 `insert_grapheme` 留下。沒有未完成的音節時不做事。
  - `Editor::instant_final_text(&self) -> Option<String>`：已確認＋整句＋不成立的注音。沒有內容或模式沒有作用時為 `None`。
- `Editor::commit()` 在這個模式送出 `instant_final_text()` 的內容。

規則：

- 倒退鍵依設計 5 的順序。取回音節：從 `com` 移除最後一個音節，`syl.load()` 後 `remove_last()`。復原確認：取出最後一筆 `Confirmed`，`is_symbol` 為真就從 `com` 刪除它，否則對它的 `span` 呼叫 `remove_selections`。
- 其他可列印的鍵、`` ` ``、CapsLock、帶 Shift 的字元、數字鍵盤：先 `finish_entering_syllable`，再回傳 `None` 交給原本的 `Entering`。`Entering` 尚未為空，所以會加入組字區而不是直接送出。不可列印的其他鍵不結束音節。
- `set_editor_options` 改變 `language_mode` 時，這個模式呼叫 `finish_entering_syllable` 而不是 `cancel_entering_syllable`。
- `set_syllable_editor` 或 `set_editor_options` 使 `instant_active()` 改變時，清空 `com`、`syl` 與 `instant`。`clear()`、`clear_composition_editor()` 也要清空 `instant`。
- Ctrl＋0、Ctrl＋1：結束音節後沿用符號輸入。Ctrl＋2～9：結束音節後對 `len-n..len` 呼叫 `learn_phrase_in_range_notify`，`n > len` 時 `Bell` 並顯示「加詞失敗：字數不符或夾雜符號」。加詞範圍與已確認的部分重疊時，把它產生的選字改成逐字的 `Manual` 選字，避免詞界跨過已確認的位置。`learn_phrase_in_range_quiet` 的 `resolve_tones` 條件擴大為 `is_google() || instant_active()`。
- 未確認的音節（含未完成的）超過 30 個時，自動確認整句的第一個 `piece`，重複到不超過 30。
- `com` 超過 `auto_commit_threshold` 時，從最前面送出已確認的詞，直到不超過或沒有已確認的詞。其餘 `Confirmed` 的 `span` 往前移，行為回傳 `Commit`。
- 這個模式的任何路徑都不可呼叫 `auto_learn`。
- `accepts_remote()` 在這個模式下另要求 `instant.highlight == 0`。`apply_remote()` 套用後重新計算候選，並以 `InstantView` 是否改變作為回傳值。

- [ ] **Step 1: 寫失敗的測試**
  - （倒退鍵的測試詞庫另含：天 ㄊㄧㄢ、田 ㄊㄧㄢˊ、聽 ㄊㄧㄥ）
  - `backspace_removes_one_symbol`：ㄊㄧㄢ（未完成）→ ㄊㄧ → ㄊ → 空。
  - `backspace_reopens_previous_syllable`：`wu0 `（ㄊㄧㄢ＋空白）後倒退鍵得到 ㄊㄧ，再打 `/`（ㄥ）得到 ㄊㄧㄥ，且只有一個音節。
  - `backspace_removes_tone_first`：`wu06`（ㄊㄧㄢˊ）後倒退鍵為 ㄊㄧㄢ。
  - `backspace_undoes_confirmation`：`5eb` 確認「中國」，倒退鍵刪掉 ㄖ，再按一次 `preedit` 為 `ㄓ ㄍ`，候選含「中國」。
  - `backspace_deletes_confirmed_symbol`：`5e`＋「，」＋`b`，確認「中國」，倒退鍵依序刪掉 ㄖ、「，」，再復原「中國」。
  - `punctuation_keeps_pending_zhuyin`：`5e` 後按 Shift＋`,`，`preedit` 為 `ㄓ ㄍ，`，整句以「，」結尾，Enter 一次送出全部。
  - `shift_letter_and_language_switch_keep_pending_zhuyin`：`5e` 後以 `set_editor_options` 切成英文，再切回中文，音節數為 2；切成英文後輸入 `A`，`preedit` 為 `ㄓ ㄍA`。
  - `invalid_syllable_becomes_text_on_language_switch`：同樣以 ㄅㄥˊ 測試，切換後 `preedit` 仍含 `ㄅㄥˊ`。
  - `keypad_digit_keeps_pending_zhuyin`：`5e` 後按數字鍵盤的 1，`preedit` 為 `ㄓ ㄍ1`。
  - `symbol_menu_hides_and_restores_candidates`：`5e` 後按 `` ` ``，`items` 為空、`preedit` 不變；按 Esc 後候選恢復，音節仍在。
  - `unsupported_layout_resets_to_normal_mode`：確認「中國」後換成 `Hsu`，`instant_view()` 為 `None`，`is_empty()` 為真，`cen ` 可打出「新」。
  - `add_phrase_takes_last_characters_in_both_directions`：兩種 `user_phrase_add_dir` 下，`5eb` 按 Ctrl＋3 都能加入三字詞，`preedit` 仍是注音，加入的讀音已補上聲調。
  - `add_phrase_across_confirmed_boundary`：確認「中國」後 Ctrl＋3，不恐慌，接著 Enter 送出的文字等於「中國」＋反白。
  - `long_input_confirms_first_word`：輸入 40 個音節，未確認的不超過 30，已確認的文字字數加未確認音節數為 40，送出後共 40 字。
  - `threshold_sends_only_confirmed_words`：`auto_commit_threshold` 為 2，`5eb` 不會送出任何字；確認「中國」後再打字，送出「中國」。
  - `history_is_untouched`：比照 `google_tests::history_is_untouched`，確認、送出多次後歷史沒有改變。
  - `reply_waits_while_highlight_moved`：`GoogleEngine`＋`FakeConverter`，反白移動後 `remote_pending()` 為假；移回第一個後為真；移動後再打一個音節也為真。
  - `final_text_includes_everything`：已確認「中國」＋ㄖ＋不成立的注音，`instant_final_text()` 為 `中國人ㄅㄥˊ`；`commit()` 送出相同文字。
  - `random_keys_keep_invariants`：沿用 `google_tests` 的 `Lcg`，3,000 次隨機按鍵（注音、聲調、空白、方向鍵、翻頁、Enter、倒退、Esc、標點、英文切換、加詞）。每次按鍵後檢查：反白在 `items` 範圍內；Enter 前記下的反白文字等於新確認或送出的文字；除了倒退、Esc 與送出之外，「`confirmed` 涵蓋的位置數＋未確認的符號數＋未完成的音節（0 或 1）」不減少。
- [ ] **Step 2: 執行** `cargo test --locked instant`，Expected：編譯失敗或測試失敗。
- [ ] **Step 3: 實作，測試通過；完整執行 `cargo test --locked`**，Expected：全過。
- [ ] **Step 4: NEWS** 的「New API」加入 `instant_candidates`、`instant_view`、`finish_entering_syllable`、`instant_final_text`（英文，沿用該檔格式）。
- [ ] **Step 5: Commit** `feat(editor): complete instant candidates editing`

---

### Task 5: 準確度與速度

**Files:**
- Create: `libchewing/examples/instant_eval.rs`、`libchewing/examples/instant_eval.tsv`
- Modify: `libchewing/src/editor/instant.rs`（只在沒有達標時）

**Interfaces:**
- 命令：`cargo run --release --example instant_eval -- <詞典目錄> <詞表.tsv> [--latency]`。詞表每行為「詞⇥以空格分隔的讀音」，讀音的一聲標為 `ˉ`，要略過。使用空白的暫存使用者資料夾。

- [ ] **Step 1: 自編 60 筆詞表** `instant_eval.tsv`，涵蓋 2～4 字詞與 ㄒㄨ、ㄓㄧ 這類切音，不取自 Gboard。
- [ ] **Step 2: 實作。** 每個詞以兩種方式逐鍵輸入，不結束最後一個音節：去掉聲調、只取每個音節的第一個符號。輸出整句候選第一名的命中率與前 5 名（整句＋開頭的詞）命中率。`--latency` 量每鍵 `process_keyevent`＋`instant_view` 的時間，依設計「驗證」的三種輸入分開列出中位數與第 95 百分位。三種輸入各自重複 20 次，並先暖身一次。
- [ ] **Step 3: 執行準確度**：詞典 `C:\Program Files\ChewingTextService\Dictionary`（唯讀），詞表 `<詞表目錄>\common-words.tsv`。Expected：不打聲調 85.4%～86.4%、只打聲母 19.5%～20.5%。基準是以空白鍵結束最後一個音節量得的，超出範圍時先找出原因，不可直接改範圍。
- [ ] **Step 4: 執行速度。** Expected：

| 輸入 | 中位數 | 第 95 百分位 |
|---|---|---|
| 不打聲調，13 音節以內 | 5 ms | 16 ms |
| 不打聲調，30 音節的最後 5 鍵 | 25 ms | 35 ms |
| 只打聲母，30 音節的最後 5 鍵 | 60 ms | 80 ms |

  開頭的詞實測查詢加排序最慢約 1 ms，瓶頸是整句轉換。先確認每次按鍵只轉換一次。仍未達標就停下來與使用者討論。
- [ ] **Step 5: Commit** `test: add instant candidates evaluation`，commit 訊息內文記錄實測數字。

---

### Task 6: tip——設定與組字區

**Files:**
- Create: `windows-chewing-tsf/tip/src/text_service/preedit.rs`
- Modify: `crates/chewing_tip_core/src/config.rs`、`tip/src/text_service/{mod,chewing,edit_session}.rs`

**Interfaces:**
- Consumes: `Editor::{instant_view, finish_entering_syllable}`、`EditorOptions::{instant_candidates, candidates_per_row}`
- Produces:
  - `ChewingTsfConfig::instant_candidates: bool`（預設 `false`，不寫入登錄檔）
  - `preedit::render_preedit(editor: &Editor) -> CompositionString`（`commit` 為空，供第二階段沿用）
  - `preedit::engine_kind(cfg: &ChewingTsfConfig, supports_toneless: bool) -> ConversionEngineKind`
  - `preedit::apply_layout_options(opt: &mut EditorOptions, cfg: &ChewingTsfConfig)`：設定 `candidates_per_page`、`candidates_per_row`
  - `CompositionString` 新欄位 `first_attribute: usize`：第一段使用哪一種底線

規則：

- 這個模式的 `segments` 為已確認、未確認兩段（空的略過），`cursor` 在最後。已確認用第一種底線，未確認用第二種，所以沒有已確認的內容時 `first_attribute` 為 1。其他模式為 0。
- 這個模式的 `segments` 與 `cursor` 以 UTF-16 單位計算。其他模式維持現有算法。
- 開啟 `instant_candidates` 且鍵盤支援時，引擎一律為 `FuzzyChewingEngine`；否則沿用 `conv_engine` 的 0、1、2。`build_editor_from_cfg` 與 `toggle_hsu_keyboard` 都要使用 `engine_kind`。
- `toggle_lang_mode` 的 `clear_syllable_editor()` 在這個模式改為 `finish_entering_syllable()`。`on_keydown` 的「text」按鍵設定在只有未完成音節時也要先 `commit()`。

- [ ] **Step 1: 寫失敗的測試**
  - `config.rs`：`instant_setting_round_trip`（寫成 TOML 再讀回為真）、`missing_instant_setting_defaults_to_false`。
  - `preedit.rs`：`normal_mode_is_unchanged`（注音在開頭、中間、結尾三種位置，`preedit`、`segments`、`cursor` 與抽出前的程式相同，先以現有程式的輸出寫成期望值）；`instant_segments`（「中國」＋`ㄖ` 為 `[(0,2),(2,3)]`，`first_attribute` 0；只有注音為一段，`first_attribute` 1）；`offsets_are_utf16_units`（已確認「𠊎」＋`ㄖ` 為 `[(0,2),(2,3)]`，`cursor` 3）；`engine_selection`（開關 × 支援與否 × `conv_engine` 0～3）；`layout_options_are_at_least_one`（`cand_per_page`、`cand_per_row` 為 0 與 -1 時都是 1，正常值不變）。
- [ ] **Step 2: 執行** `cargo test -p chewing_tip_core -p chewing_tip`，Expected：編譯失敗。
- [ ] **Step 3: 先只把 `update_preedit` 的組字部分抽成 `render_preedit`**，`normal_mode_is_unchanged` 通過後 commit `refactor(tip): extract preedit rendering`。
- [ ] **Step 4: 實作其餘部分**，測試通過。
- [ ] **Step 5: Commit** `feat(tip): show zhuyin preedit in instant mode`

---

### Task 7: tip——候選視窗

**Files:**
- Modify: `tip/src/text_service/{chewing,edit_session}.rs`、`tip/src/text_service/ui_elements/candidate_list.rs`

**Interfaces:**
- Consumes: `InstantView`、`render_preedit`
- Produces:
  - `candidate_list::Model` 新欄位 `has_sentence: bool`、`show_selkeys: bool`（現有呼叫端分別為 `false`、`true`）
  - `candidate_list::wrap_sentence(text: &str, width: usize) -> String`：每 `width` 個字（grapheme）換行
  - `CompositionString` 新欄位 `anchor: Option<(usize, ComObject<CandidateList>)>`：未確認注音的起點（UTF-16）與要移動的視窗

規則：

- `update_candidates`：`instant_view()` 有值且編輯器不在選字狀態時，`items` 不為空就以它建立 `Model` 並顯示，為空就隱藏。反白用 `view.highlighted`，`use_cursor` 一律為真，頁碼為 `page + 1`。其他情況維持原本流程。
- 簡體輸出時，這個模式的候選文字也經過 `zhconv`。
- 版面：`has_sentence` 時第 0 筆獨佔第一列並橫跨所有欄，以 `wrap_sentence(…, 24)` 換行；其餘從第二列開始排。`show_selkeys` 為假時不畫標號，也不保留標號寬度。`build_scene` 依 `selkeys` 配對候選的寫法要改，標號不足時候選不可消失。
- `ITfCandidateListUIElement` 的筆數、文字與反白直接使用 `items`，所以無視窗的環境也能看到整句。
- `on_keydown` 在這個模式且不在選字狀態時，不呼叫 `filter_key_event`，方向鍵與 Enter 交給 `process_keyevent`。
- 視窗定位：新建視窗時先用 `get_selection_rect`（此時就是注音的起點）。之後由 `SetCompositionString::DoEditSession` 寫入文字後，取 `anchor` 位置的 `GetTextExt`，以 `rect.left`、`rect.bottom` 移動視窗。取得失敗（例如 `TF_E_NOLAYOUT`）就不移動。這段只使用傳入的 `ComObject`，不碰 `TextService::inner`。重用 `pending_edit` 時 `anchor` 一併更新。

- [ ] **Step 1: 寫失敗的測試**（`candidate_list.rs`）：`wrap_sentence_by_grapheme`（24 字不換行、25 字換一次、空字串不變、含「𠊎」仍以字計算）；`layout_places_sentence_on_its_own_row`，把「第幾筆在第幾列第幾欄」抽成 `fn cell_of(index: usize, cols: usize, has_sentence: bool) -> (usize, usize)`，`cell_of(0, 3, true)` 為 `(0, 0)`、`cell_of(1, 3, true)` 為 `(1, 0)`、`cell_of(4, 3, true)` 為 `(2, 0)`、`cell_of(4, 3, false)` 為 `(1, 1)`。
- [ ] **Step 2: 執行** `cargo test -p chewing_tip`，Expected：編譯失敗。
- [ ] **Step 3: 實作**，測試通過。對 x86_64 與 i686 執行 `cargo check --locked`，Expected：通過。
- [ ] **Step 4: 逐條對照規則檢查**，並確認新程式沒有 `unwrap()`，也沒有在 `DoEditSession` 使用 `inner`。
- [ ] **Step 5: Commit** `feat(tip): show instant candidate window`

---

### Task 8: tip——組字中斷

**Files:**
- Modify: `tip/src/text_service/chewing.rs`

**Interfaces:**
- Consumes: `Editor::instant_final_text`、`set_composition_string`、`on_composition_terminated_tail`

規則：

- `on_composition_terminated(ecwrite, composition)`：清除顯示屬性前，若 `instant_final_text()` 有值，對組字範圍呼叫 `SetText(ecwrite, 0, …)`。失敗時只記錄「無法寫入」與錯誤碼，保留原文字並繼續清理。
- `on_kill_focus`：組字中且 `instant_final_text()` 有值時，先以 `set_composition_string(context, 最終文字, "", vec![], 0)` 送出，再 `end_composition`，最後 `chewing_editor.clear()`，避免下次打字又出現同一段。
- 兩條路徑都套用現有的簡體轉換。不可重複送出：清理後 `instant_final_text()` 必須為 `None`。
- 延後處理的情況（`composition_terminated` 為真，由 `tail_handler` 補做）沒有寫入權限，文字維持注音，記錄一次。
- 其他模式的行為不變。

- [ ] **Step 1: 寫失敗的測試**：把「中斷時要寫入的文字」抽成 `fn interrupted_text(editor: &Editor, simplified: bool) -> Option<String>`（放在 `preedit.rs`）。`interrupted_text_uses_best_sentence`：`5eb` 為整句候選；`normal_mode_writes_nothing`：一般模式為 `None`；`cleared_editor_writes_nothing`：`clear()` 後為 `None`。
- [ ] **Step 2: 執行** `cargo test -p chewing_tip`，Expected：編譯失敗。
- [ ] **Step 3: 實作**，測試與兩個 target 的 `cargo check --locked` 通過。TSF 行為由 Task 11 手動驗證。
- [ ] **Step 4: Commit** `feat(tip): keep converted text when composition is interrupted`

---

### Task 9: 設定程式

**Files**（`windows-chewing-preferences`）：
- Create: `src/instant.ts`、`tests/instant.test.ts`
- Modify: `src/App.tsx`、`src/config.tsx`、`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock`、`package.json`

**Interfaces:**
- Produces: `export function supportsInstant(layout: number | undefined): boolean`，支援 0、2、3、4、6、12、13、14、15、16，`undefined` 為假。

- [ ] **Step 1: 依 modern-web-guidance 技能查詢表單停用與說明文字的做法，再開始修改介面。**
- [ ] **Step 2: 寫失敗的測試**（`node --test`，放在 `src` 外）：0～16 逐一檢查，`undefined` 與 99 為假。`package.json` 加入 `"test": "node --test \"tests/*.test.ts\""`。執行 `npm test`，Expected：找不到模組。
- [ ] **Step 3: 實作 `instant.ts`**，測試通過。
- [ ] **Step 4: 修改相依**：`chewing_tip_core = { path = "../../windows-chewing-tsf/crates/chewing_tip_core" }`，`[patch."crates-io"] chewing = { path = "../../libchewing" }`。`cargo build` 成功。
- [ ] **Step 5: 修改介面**
  - （試用後已改為「模式」選單中的一項，以設計文件為準）「模式」選單上方加勾選項「即時候選（類似手機注音，可不打聲調）」（`instant_candidates`）。
  - 鍵盤不支援時停用，說明「只支援標準、倚天 41 鍵、精業與 IBM 鍵盤」。已勾選的值保留，換回支援的鍵盤後恢復。
  - 勾選且鍵盤支援時，「模式」選單停用，說明「即時候選使用自己的選字方式」。
- [ ] **Step 6: 驗證**：`npm test`、`npm run build`、`cargo test`。以 `CHEWING_USER_PATH` 指到暫存資料夾執行程式並截圖：勾選後存檔，設定檔為 `instant_candidates = true`，重新開啟仍勾選；換成許氏後停用；其他設定值不變。
- [ ] **Step 7: Commit** `feat: add instant candidates option`

---

### Task 10: 安裝檔與文件

**Files:**
- Modify: `build-installer-x64.ps1`、`README.md`、`CHANGELOG.md`、`docs/superpowers/plans/2026-12-15-google-engine-phase2-windows.md`

- [ ] **Step 1: 建置腳本**新增參數 `-PreferencesDir`，預設 `..\windows-chewing-preferences`。資料夾存在時執行 `npm ci`、`npm run tauri build -- --no-bundle`，使用產生的 `ChewingPreferences.exe`；不存在時沿用 `-ComponentsDir` 的版本，並警告「這個版本的設定程式可能沒有即時候選選項，存檔會關閉這項設定」。`-SkipBuild` 時使用現有產物。有原始碼版本時，缺件檢查不再要求 `-ComponentsDir` 內的 `ChewingPreferences.exe`。編譯設定程式前後要還原 `RUSTFLAGS`。
- [ ] **Step 2: 文件**：README 說明開啟方式、按鍵與支援的鍵盤；CHANGELOG 的 Unreleased 加入功能。第二階段計畫加註：`render_preedit` 已存在於 `preedit.rs`，Task 8 沿用；設定程式建置與 `-PreferencesDir` 已完成，Task 10 沿用；`engine_kind` 要在即時候選且 `conv_engine = 3` 時回傳 `GoogleEngine`。
- [ ] **Step 3: Commit 後建置 MSI**：`./build-installer-x64.ps1 -ComponentsDir E:\Works\rust_project\windows-chewing-tsf\build\installer -UpdateVersion`。Expected：產生 MSI，版本高於目前安裝的 26.12.764，DLL 後綴也不同。
- [ ] **Step 4: 不安裝的檢查**：以 `msiexec /a <msi> /qn TARGETDIR=<暫存資料夾>` 解開，確認有新的 `ChewingPreferences.exe` 與 x64、x86 兩種 DLL，並執行解開的設定程式確認有新選項。
- [ ] **Step 5: Commit** `build: ship preferences built from source`（含版本檔）

---

### Task 11: 整體驗證（需要使用者）

- [ ] **Step 1: 自動檢查**：三個 repo 的完整測試；`chewing_tip` 的 x86_64 與 i686 release 建置；Task 5 的準確度與速度重跑一次。
- [ ] **Step 2: 最終審查**（依執行方式）並完成修正後，重新建置 MSI。
- [ ] **Step 3: 請使用者確認後安裝。** 先告知：會取代目前的輸入法、需要系統管理員權限、可能要重新登入；退回方式是重新安裝 `E:\Works\rust_project\windows-chewing-tsf\dist\windows-chewing-tsf-26.12.764-x64.msi`。備份 `%USERPROFILE%\Chewing`。
- [ ] **Step 4: 手動清單**（使用者操作，逐項記錄結果；做不到的如實記為「未驗證」）：

| 項目 | 預期 |
|---|---|
| 升級後未開啟選項 | 行為與先前相同 |
| 模式選「即時候選」後，在記事本輸入 ㄓㄍㄖ | 注音留在上方，候選有「中國人」，Enter 一次送出 |
| 逐詞確認一句話 | 已確認的字在前，底線不同，剩下的注音繼續選 |
| 方向鍵、翻頁、Home | 反白移動符合設計，畫面不閃爍 |
| 記事本、Chrome、Word、一個 UWP App、一個 32 位元 App | 視窗在注音起點下方，打字時不左右移動 |
| 在螢幕右下角打長句 | 視窗完整留在螢幕內，整句會換行 |
| 打到一半點到別處、切換視窗、關閉 App | 文件留下組好的字，不是注音，也沒有重複 |
| 打到一半按 Shift 切換中英文、輸入標點、開符號選單 | 注音不消失 |
| 用 Ctrl＋F12 切換簡體 | 候選與送出的文字都是簡體 |
| 深色主題與自訂配色 | 候選清楚可讀 |
| 設定程式存檔後重開 | 選項維持開啟 |
| 改回其他模式 | 回到原本的打法 |

- [ ] **Step 5:** 有問題時以 superpowers:systematic-debugging 找出原因，先寫能重現的測試再修正（TSF 介面部分除外，記錄重現步驟）。
- [ ] **Step 6:** 依 superpowers:finishing-a-development-branch 收尾。三個 repo 的合併與推送由使用者決定，只能推到 `rookie`。完成後更新記憶，並提醒使用者可以繼續 Google 第二階段。

# 預測下個字 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 中文送出後列出接下來可能的字詞，按 ↓ 進入、Enter 接上，其他按鍵不受影響。

**Architecture:** libchewing 新增沒有狀態的查詢 `Editor::predict_next`。windows-chewing-tsf 以純邏輯的
`Predictor` 管理前文與反白，`ChewingTextService` 用另一個候選視窗顯示。設定值放在
`chewing_tip_core`，設定程式只加勾選項。

**Tech Stack:** Rust、TSF（windows crate）、React + Fluent UI

**Spec:** `docs/superpowers/specs/2026-12-26-next-word-prediction-design.md`

## Global Constraints

- 三個專案各開分支 `next-word`；路徑以 `F:\Works\chewing\` 為準。
- 註解使用繁體中文與台灣用詞。
- 只用 `--release` 編譯與測試，`-j 13`、`--test-threads=13`，並先限制核心與優先權。不執行 `cargo clean`。
- 最多 5 個預測，前文最多 3 個漢字，虛字：`的了是在和與及也就都而但或於之吧嗎呢啊嘛呀`。
- `is_composing()` 的意義不變。預測視窗不可存入 `candidate_list`。
- 預測失敗只記錄，不可影響已送出的文字，也不可 panic。

## Review Focus

1. 聊天程式中送出中文後立刻按 Enter：必須傳到程式（Task 3 `enter_before_entering_passes`）。
2. 預測出現時繼續打注音、數字鍵：照常組字（Task 3 `other_keys_dismiss_and_pass`）。
3. 移動游標後再送字，前文不可接到舊位置（Task 3 `passed_key_forgets_context`，滑鼠見 Task 5）。
4. 簡體輸出時接上預測後繼續預測，前文仍要是正體（Task 3 `context_stays_traditional`）。
5. 語言模型是空的或前文是罕用字：回傳空清單（Task 2 `nothing_to_predict`）。

---

### Task 1: 語言模型列出接續詞

**Files:**
- Modify: `libchewing/src/lm/static_lm.rs`（方法加在 `bigram` 之後，測試加在既有 `mod tests`）

**Interfaces:**
- Produces: `StaticLm::following(&self, wid: WordId) -> Vec<(WordId, f64)>`，值為 log10 機率，依欄位順序，沒有資料時為空。

- [ ] **Step 1: 寫測試**，用既有的 `roundtrip(mode)` 模型，Eager 與 Lazy 各跑一次：
  `following_lists_the_whole_row`：對每個列，`following(row)` 的每一筆 `(col, p)` 滿足 `p == lm.bigram(row, col)`，
  且筆數等於該列寫入的 bigram 數。
  `following_unknown_word_is_empty`：`following(WordId(u32::MAX - 10))` 與 `StaticLm::new().following(WordId(0))` 都是空的。
- [ ] **Step 2:** `cargo test --release -j 13 --lib following -- --test-threads=13`，預期編譯失敗，找不到 `following`。
- [ ] **Step 3:** 實作。列的範圍取自 `row_index`；`Varint` 從 `row_byte_offsets` 起逐一 `decode_varint` 累加，與 `get_lazy` 相同。
- [ ] **Step 4:** 重跑，預期通過。
- [ ] **Step 5:** `git commit -m "feat(lm): list the words that follow a word"`

### Task 2: 查詢預測

**Files:**
- Create: `libchewing/src/editor/predict.rs`（含單元測試）
- Modify: `libchewing/src/editor/mod.rs`（宣告模組、`SharedState` 加欄位、公開方法）
- Modify: `libchewing/NEWS`

**Interfaces:**
- Consumes: `StaticLm::following`、`StaticLm::unigram`、`StringTable::{get_wid, get_text, len}`
- Produces: `Editor::predict_next(&self, context: &str, limit: usize) -> Vec<String>`

`predict.rs` 內：
- `const LOOK_BACK: usize = 3;`、`const PARTICLES: &str`
- `struct PrefixIndex(Box<[WordId]>)`：內建詞表中全為漢字的詞，依文字排序，以 `partition_point` 找出相同開頭的範圍。
  `SharedState` 以 `OnceCell<PrefixIndex>` 保存，第一次預測時才建立。
- `fn level(ctx, suffix: &str) -> Vec<(String, f64)>`：一層的結果，由高到低，同分依文字排序。

`level` 的算法：`best[i]` 記錄前 `i` 個字切成詞、最後一個詞是 `v` 的機率（線性值，相同的 `v` 相加）。
`best[i][s[..i]] = unigram`；`best[i][s[j..i]] += best[j][v] * bigram(v, s[j..i])`，沒有收錄的詞對跳過。
結果有三個來源，相同的文字相加：
1. 以整個 `s` 開頭且更長的詞，機率為 unigram。
2. `best[i]`（`0 < i < n`）的每個 `v`，`following(v)` 中以 `s[i..]` 開頭且更長的詞。
3. `best[n]` 的每個 `v`，`following(v)` 的所有詞。

是否收錄以 `following` 為準，不可用 `bigram()`，它對沒收錄的詞對會回傳預設值。
unigram 只採用語言模型實際收錄的詞，不可用 `unigram()` 的下限值充當機率。

- [ ] **Step 1: 寫測試**。以 `StaticLmCompiler` 與 `StringTableBuilder` 建立小模型：
  詞 `吃 晚 晚餐 晚飯 晚上 位元 組 的 版本 了`；`晚上` 的 unigram 高於 `晚餐`，`晚餐` 高於 `晚飯`；
  bigram `吃→晚餐`＞`吃→晚飯`，`位元→的`＞`位元→組`＞`位元→版本`，`晚→了`。

```rust
assert_eq!(["餐", "飯", "上", "了"], *ed.predict_next("要去吃晚", 5)); // longer_context_first
assert_eq!(["組", "版本", "的"], *ed.predict_next("位元", 5));         // particles_go_last
assert_eq!(["組"], *ed.predict_next("位元", 1));                       // limit_is_respected
assert_eq!(ed.predict_next("吃晚", 5), ed.predict_next("你好吃晚", 5)); // only_last_three_matter
```

  `nothing_to_predict`：`""`、`"，"`、`"abc"`、`"龘"`、`limit = 0`，以及 `Editor::fallback()` 查 `"吃晚"`，都是空的。
  `context_after_punctuation`：`"位元，吃晚"` 與 `"吃晚"` 結果相同（只取結尾連續的漢字）。
- [ ] **Step 2:** `cargo test --release -j 13 --lib predict -- --test-threads=13`，預期編譯失敗。
- [ ] **Step 3:** 實作。
- [ ] **Step 4:** 重跑，預期通過；再跑整個 `--lib`，預期沒有新的失敗。
- [ ] **Step 5: 以真實詞庫驗證**：新增 `#[ignore]` 測試 `real_dictionary`，路徑取自環境變數 `CHEWING_PATH`
  （設為 `windows-chewing-tsf\build\installer\Dictionary`），預期：
  `要去吃晚` 前兩名為 `餐、飯`；`位元` 第一名為 `組`；`生日快` 第一名為 `樂`；`今天天氣` 第一名為 `好`。
  同時印出第一次（含建立索引）與之後 1000 次的平均時間。切換程式時編輯器會重建，所以第一次要在 50 ms 內，之後 5 ms 內。
  超過時停下來回報，不可放寬。
- [ ] **Step 6:** NEWS 加一行，`git commit -m "feat(editor): predict the next word"`

### Task 3: 預測的按鍵邏輯

**Files:**
- Create: `windows-chewing-tsf/tip/src/text_service/predictor.rs`（含單元測試，不使用 TSF）
- Modify: `windows-chewing-tsf/tip/src/text_service/mod.rs`（宣告模組）

**Interfaces:**
- Produces:

```rust
pub(super) const MAX_PREDICTIONS: usize = 5;
pub(super) enum PredictKey { Pass, Redraw, Close, Accept(String) }
impl Predictor { // derive Default
  /// 記住送出的正體文字，只留結尾連續的漢字，最多 3 個。
  pub(super) fn remember(&mut self, committed: &str);
  pub(super) fn context(&self) -> &str;
  pub(super) fn show(&mut self, items: Vec<String>);
  pub(super) fn items(&self) -> &[String];
  pub(super) fn selected(&self) -> Option<usize>;
  /// 不改變狀態，供 on_test_keydown 判斷是否要攔下。
  pub(super) fn handles(&self, evt: &KeyboardEvent) -> bool;
  /// 處理按鍵。不處理時關閉預測並回傳 Pass。
  pub(super) fn press(&mut self, evt: &KeyboardEvent, per_row: usize) -> PredictKey;
  pub(super) fn close(&mut self);          // 只關閉清單
  pub(super) fn forget(&mut self);         // 關閉並清空前文
}
```

- [ ] **Step 1: 寫測試**（清單為 `["餐","飯","上"]`，`per_row = 5`，除非另外註明）：
  - `enter_before_entering_passes`：未進入時 Enter、空白鍵、Esc 的 `handles` 為假，`press` 為 `Pass`，之後 `items()` 為空。
  - `down_enters_then_enter_accepts`：↓ → `Redraw` 且 `selected() == Some(0)`；→ → `Some(1)`；Enter → `Accept("飯")`，之後 `items()` 為空。
  - `other_keys_dismiss_and_pass`：進入前後按 `1`、`j`、Backspace 都是 `Pass` 且清單消失。
  - `modified_down_passes`：Shift＋↓、Ctrl＋↓ 為 `Pass`。
  - `up_on_first_row_leaves`：進入後按 ↑ → `Redraw`，`selected() == None`，`items()` 不變。
  - `moves_stay_in_range`：`per_row = 2`；在最後一個按 →、↓ 不動，在第一個按 ← 不動，↓ 由 0 到 2。
  - `esc_closes`：進入後 Esc → `Close`，前文保留。
  - `context_keeps_last_three_han`：`remember("要去")`、`remember("吃晚")` → `"去吃晚"`；`remember("好，")` → `""`；`remember("abc天氣")` → `"天氣"`。
  - `passed_key_forgets_context`：`forget()` 後 `context()` 為 `""`、`items()` 為空。
  - `context_stays_traditional`：`remember("電腦")` 後 `context() == "電腦"`，`Accept` 回傳的是 `show` 傳入的原文。
- [ ] **Step 2:** `cargo test --release -j 13 -p chewing_tip predictor -- --test-threads=13`，預期編譯失敗。
- [ ] **Step 3:** 實作。
- [ ] **Step 4:** 重跑，預期通過。
- [ ] **Step 5:** `git commit -m "feat(tip): decide what keys do while predictions are shown"`

### Task 4: 設定

**Files:**
- Modify: `windows-chewing-tsf/crates/chewing_tip_core/src/config.rs`（比照 `share_lang_mode` 的欄位、預設值、測試）
- Modify: `windows-chewing-preferences/src/config.tsx`（`predict_next: boolean`）
- Modify: `windows-chewing-preferences/src/App.tsx`（放在「所有程式共用中英文狀態」之後）

**Interfaces:**
- Produces: `ChewingTsfConfig::predict_next: bool`，預設 `true`

- [ ] **Step 1: 寫測試** `predict_next_round_trip`，內容比照 `share_lang_mode_round_trip`：設為假可存回，舊設定檔為真。
- [ ] **Step 2:** `cargo test --release -j 13 -p chewing_tip_core predict_next`，預期編譯失敗。
- [ ] **Step 3:** 實作欄位；勾選項 `label="預測下個字"`、`name="predict_next"`，外層 `Tooltip` 內容為
  「送出中文後列出接下來可能的字詞。按 ↓ 進入，按 Enter 接上；繼續打字就會消失。」
- [ ] **Step 4:** 重跑測試，並在設定程式執行 `npm test` 與 `npm run build`，預期通過。
- [ ] **Step 5:** 兩個專案各自提交 `feat: add an option to predict the next word`

### Task 5: 顯示與接上預測

**Files:**
- Modify: `windows-chewing-tsf/tip/src/text_service/chewing.rs`
- Modify: `windows-chewing-tsf/tip/src/text_service/mod.rs`（`ITfTextEditSink`、`Deferred::CaretMoved`）
- Modify: `windows-chewing-tsf/README.md`、`windows-chewing-tsf/CHANGELOG.md`

**Interfaces:**
- Consumes: `Editor::predict_next`、`Predictor`、`cfg.chewing_tsf.predict_next`
- Produces: `ChewingTextService` 欄位 `predictor: Predictor`、`prediction_list: Option<ComObject<CandidateList>>`；
  方法 `refresh_predictions(&mut self, context: &ITfContext)`、`forget_predictions(&mut self)`

- [ ] **Step 1: 按鍵。** `on_test_keydown` 取得 `evt` 並確認文件可寫後，若 `predictor.handles(&evt)` 直接回傳 `Ok(true)`。
  其餘路徑不變。把現有內容移到 `test_keydown`，由外層依結果處理：回傳假且不是單獨的修飾鍵時 `forget_predictions()`；
  回傳真時只關閉清單，前文留給接著送出的文字。
- [ ] **Step 2: 接上。** `on_keydown` 在快速鍵之前交給 `predictor.press`：`Redraw` 更新視窗；`Close` 隱藏；
  `Accept(text)` 以 `insert_text` 送出（輸出簡體時先轉換），`remember` 正體原文後 `refresh_predictions`；三者都回傳 `Ok(true)`。`Pass` 往下走原本的流程。
- [ ] **Step 3: 送出後預測。** `on_keydown` 的兩個送出路徑都 `remember` 轉換前的文字。
  只有 `predict_next` 開啟、中文模式、`instant_view()` 有值、編輯器與注音都空、`text_action` 為 `None` 時才 `refresh_predictions`，
  而且要在寫入文字的要求送出之後。`text_action` 有值時 `forget_predictions()`。
- [ ] **Step 4: 視窗。** `refresh_predictions` 沒有結果時隱藏；有結果時建立 `CandidateList`，`Model` 使用 `styled_model`，
  `has_sentence: false`、`show_selkeys: false`、`total_page: 1`、`current_page: 1`、`use_cursor: selected().is_some()`。
  位置用 `get_selection_rect` 與 `follow`；取得空白的 `RECT` 時不顯示並關閉。確認單頁時不畫頁碼，會畫的話把 `total_page` 設為 0。
- [ ] **Step 5: 關閉時機。** `on_kill_focus`、`on_kill_thread_focus`（在提早返回之前）、`toggle_lang_mode`、`apply_runtime_config`、
  `on_composition_terminated` 呼叫 `forget_predictions()`。
- [ ] **Step 6: 滑鼠。** 顯示預測時對 context 註冊 `ITfTextEditSink`，關閉時解除。`OnEndEdit` 中
  `GetSelectionStatus` 為真，且 `ITfContext::InWriteSession(tid)` 為假時，以 `handle_or_defer(Deferred::CaretMoved)` 呼叫
  `forget_predictions()`。比照既有的 `*_while_busy_*` 測試，加入 `caret_move_while_busy_is_handled_afterwards`。
- [ ] **Step 7:** `cargo test --release -j 13 -p chewing_tip -p chewing_tip_core -- --test-threads=13`，預期全部通過。
- [ ] **Step 8:** README 的「Instant Candidates」加上按鍵說明與關閉方法，CHANGELOG 加一行，
  `git commit -m "feat(tip): offer predictions after sending text"`

### Task 6: 打包與實機驗證

- [ ] **Step 1:** 執行 `build-installer-x64.ps1 -UpdateVersion`，預期產生新版號的 MSI；版本檔提交為 `build: bump version to <版本>`。
- [ ] **Step 2:** 請使用者安裝後，在記事本、瀏覽器文字框、一個聊天程式各確認：
  1. 打「要去吃晚」送出 → 出現「餐、飯」；↓、Enter → 接上「餐」，並出現新的預測。
  2. 送出後直接按 Enter → 換行或傳送，預測消失。
  3. 送出後繼續打注音 → 正常組字，第一個音沒有遺失。
  4. 送出後用滑鼠點別處、切換視窗 → 預測消失。
  5. 送出後 Ctrl＋C、Ctrl＋Z、Backspace → 照常作用。
  6. 設定程式關閉「預測下個字」→ 不再出現。

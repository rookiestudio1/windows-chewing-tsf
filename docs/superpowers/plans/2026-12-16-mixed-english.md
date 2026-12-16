# 即時候選中英混打 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 即時候選模式中，按鍵同時以注音與英文解讀，英文明顯合理時排第一。

**Architecture:** 組字區（`com`＋`syl`）仍以注音保存，英文是疊在上面的另一種讀法。由音節反推按鍵得到一串「格」，純函式決定哪些格是英文，再組出含英文的候選。確認含英文的候選時才改寫組字區。

**Tech Stack:** Rust（libchewing、chewing_tip）、SCOWL 2020.12.07

**Spec:** `docs/superpowers/specs/2026-12-16-mixed-english-design.md`（前置：`2026-12-16-instant-candidates-design.md`）

## Global Constraints

- 工作目錄 `E:\Works\rust_project\instant-candidates\`，分支 `feat/instant-candidates`。不 push、不 merge、不開 PR。不可修改 `E:\Works\rust_project\google-phase2`。
- 禁止使用 WSL。編譯設 `CARGO_BUILD_JOBS=4`，同時最多 3 個行程，大量編譯前先 commit。
- 程式註解與文件用繁體中文；Rust 用 rustfmt 預設格式。`git add` 指定檔名。
- Commit 結尾用本工作階段的 `Co-Authored-By` 與 `Claude-Session` 兩行。
- 只在 `instant_active()` 且鍵盤為標準排列時有作用；其他情況的行為與輸出完全不變，現有測試全部通過。
- 句中切出的英文至少 4 個字母；整段的英文至少 2 個字母。比對不分大小寫，輸出保留使用者打的大小寫。
- 詞表只能來自 SCOWL 10～35 級與自行整理的補充表。不可使用 Gboard 或 Chrome 的詞表。
- 只記錄使用者從候選選取的英文字，其他輸入一律不寫入檔案。

## Review Focus

1. 中文使用者的候選不可變差：英文只有在設計列出的條件下才能排到中文前面。（Task 3、7）
2. 確認、復原、退格、中斷後，畫面與送出的文字一致，按鍵不可無聲消失。（Task 4、7）
3. 「T恤」「A方案」「B組」仍然打得出來。（Task 5）
4. Dvorak 等鍵盤用使用者看到的字母判斷，不是 QWERTY 的位置。（Task 3）
5. 記住的字：檔案唯讀、損毀、兩個程式同時寫入時，打字不受影響也不會互相覆蓋。（Task 6）

---

## 名詞

「格」（cell）：未確認內容的最小單位，依序為每個音節的聲母、介音、韻母、聲調，或一個文字符號。
音節內的順序固定（`starts_new_syllable` 保證），所以標準排列可以由音節還原按鍵；已用 30,278 組字母驗證。
空白鍵不留在組字區，另外記錄位置，稱為「斷點」。「詞塊」（token）是斷點、文字符號與兩端之間的連續按鍵。

---

### Task 1: 英文詞表

**Files:**
- Create: `libchewing/src/editor/english.rs`、`libchewing/src/editor/data/english.txt`、`english_extra.txt`、`english-LICENSE.txt`
- Modify: `libchewing/src/editor/mod.rs`（宣告模組）、`libchewing/.gitattributes`

**Interfaces:**
- Produces: `pub(crate) fn is_word(text: &str) -> bool`；`pub(crate) fn is_prefix(text: &str) -> bool`（有任何字以它開頭，含相同）。兩者不分大小寫。

- [ ] **Step 1: 產生詞表**。`english.txt`：SCOWL `final/` 的 `english-words`、`american-words` 的 10、20、35 級，保留全為小寫 a–z 且 2 個字母以上的字，依位元組排序、去重複、LF 換行（39,095 字）。`english_extra.txt`：自行整理約 200 個 SCOWL 沒有的字，一律小寫、同樣排序，至少包含 `app ok google iphone facebook youtube pdf usb wifi online github ppt login netflix instagram api`。`english-LICENSE.txt`：SCOWL 的 `Copyright` 全文，開頭以中文註明來源、版本與篩選方式。`.gitattributes` 將兩個詞表設為 `text eol=lf`。
- [ ] **Step 2: 寫失敗的測試**（`english.rs`）

```rust
#[test]
fn finds_words_and_prefixes() {
    for word in ["the", "meeting", "Google", "APP", "zoom"] {
        assert!(is_word(word), "{word}");
        assert!(is_prefix(word), "{word}");
    }
    assert!(is_prefix("meeti") && !is_word("meeti"));
    for text in ["", "a", "xqz", "meetingg", "中", "it's"] {
        assert!(!is_word(text), "{text}");
    }
    assert!(!is_prefix("xqz") && !is_prefix(""));
}

#[test]
fn lists_are_sorted_lowercase_lines() {
    for list in [WORDS, EXTRA] {
        let words: Vec<_> = list.split_terminator('\n').collect();
        assert!(words.is_sorted_by(|a, b| a < b));
        assert!(words.iter().all(|w| w.len() > 1 && w.bytes().all(|b| b.is_ascii_lowercase())));
    }
}
```

- [ ] **Step 3: 執行** `cargo test --lib english`，Expected: 編譯失敗（函式不存在）。
- [ ] **Step 4: 實作**。`const WORDS: &str = include_str!(...)`、`EXTRA` 相同。直接在文字上做二分搜尋（移到行首再比較），不可建立索引：輸入法會載入每個程式，不應增加每個行程的記憶體。
- [ ] **Step 5: 執行**同一指令，Expected: 2 passed。
- [ ] **Step 6: Commit** `feat: add a built-in English word list`

### Task 2: 切分

**Files:**
- Create: `libchewing/src/editor/english_split.rs`（含測試）
- Modify: `libchewing/src/editor/mod.rs`

**Interfaces:**
- Consumes: 無（詞表以 trait 傳入）
- Produces:

```rust
/// 未確認內容的一格。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Cell {
    /// 可以當成英文的按鍵，保留大小寫。
    Letter(char),
    /// 其他注音或聲調鍵。
    Key,
    /// 標點等文字符號。
    Text,
}
/// 一段按鍵當成中文時的合理程度。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Reading { SingleWord, Complete, Loose }
pub(crate) trait Lexicon {
    fn is_word(&self, text: &str) -> bool;
    fn is_prefix(&self, text: &str) -> bool;
    /// 使用者選過的字。
    fn is_chosen(&self, text: &str) -> bool;
}
/// 英文的範圍，依序且不重疊。`breaks` 為斷點後第一格的位置。
pub(crate) fn split(cells: &[Cell], breaks: &BTreeSet<usize>, lexicon: &dyn Lexicon,
    reading: &dyn Fn(Range<usize>) -> Reading) -> Vec<Range<usize>>;
/// 整段是否為單一詞塊而且全是字母，是的話回傳文字。
pub(crate) fn whole_word(cells: &[Cell], breaks: &BTreeSet<usize>) -> Option<String>;
```

每個詞塊的規則：

1. 全是字母、至少 2 格、開頭小寫：`is_chosen`，或 `is_word` 且 `reading != SingleWord` → 整塊英文。`is_word` 但中文是單一詞 → 整塊中文，而且**不再掃描**（否則 `rule`＝交給 會被 4 字母規則切走）。
2. 從大寫字母到詞塊結尾全是字母、至少 2 格：是字、選過的字或其開頭 → 英文；否則大寫之後的部分 `reading` 為 `SingleWord` 或 `Complete` → 不切；否則英文。大寫在詞塊中間時，前面的部分另外依規則 3 掃描。
3. 其他：在連續的字母中找 4 格以上、`is_word` 或 `is_chosen` 的字。選字母總數最多的；相同時字數最少；再相同時較早開始的。
4. 規則 3 找到的字後面接著字母直到詞塊結尾，而且合起來是某個字的開頭 → 延伸到結尾。

`Reading`：`SingleWord` 表示整句只有一個詞；`Complete` 表示每個音節都有介音或韻母；其餘為 `Loose`。只在需要時呼叫，因為要執行轉換。

- [ ] **Step 1: 寫失敗的測試**。輔助函式 `cut(keys, reading) -> Vec<&str>`：`a-zA-Z` 為 `Letter`，空格為斷點，`，` 為 `Text`，其他為 `Key`；詞表為 `google good morning meet meeting by rule how are you app claude`，`chosen` 為 `zzbot`。

```rust
#[test]
fn whole_token_follows_the_dictionary() {
    assert_eq!(vec!["google"], cut("google", Loose));
    assert_eq!(vec!["by"], cut("by", Loose));
    assert!(cut("by", SingleWord).is_empty());
    assert!(cut("rule", SingleWord).is_empty()); // 不可再被 4 字母規則切走
    assert_eq!(vec!["zzbot"], cut("zzbot", SingleWord)); // 選過的字優先
    assert!(cut("xqz", Loose).is_empty());
}
#[test]
fn spaces_separate_tokens() {
    assert_eq!(vec!["good", "morning"], cut("good morning", Loose));
    assert_eq!(vec!["how", "are", "you"], cut("how are you", Loose));
}
#[test]
fn words_inside_a_sentence_need_four_letters() {
    assert_eq!(vec!["meeting"], cut("rup wu0meetinge93", Loose));
    assert!(cut("wu0app", Loose).is_empty());
    assert_eq!(vec!["google", "meet"], cut("googlemeet3", Loose));
}
#[test]
fn longer_word_in_progress_stays_english() {
    assert_eq!(vec!["meeti"], cut("wu0meeti", Loose));
    assert_eq!(vec!["meet"], cut("wu0meetx", Loose));
}
#[test]
fn capital_starts_a_word() {
    assert_eq!(vec!["Cla"], cut("Cla", Complete)); // claude 的開頭
    assert_eq!(vec!["Xqzw"], cut("Xqzw", Loose));
    assert!(cut("Tvm", Complete).is_empty()); // T恤
    assert_eq!(vec!["Xqzw"], cut("ji3Xqzw", Loose));
    assert_eq!(vec!["Xqzw"], cut("ji3Xqzw vu,4", Loose));
    assert!(cut("Byj3", Loose).is_empty()); // B組
}
#[test]
fn punctuation_ends_a_word() {
    assert_eq!(vec!["google"], cut("google，xu3", Loose));
}
```

- [ ] **Step 2: 執行** `cargo test --lib english_split`，Expected: 編譯失敗。
- [ ] **Step 3: 實作** `split`、`whole_word`。規則 3 以動態規劃計算，字長上限為 30。
- [ ] **Step 4: 執行**同一指令，Expected: 6 passed。
- [ ] **Step 5: Commit** `feat: find English words among typed keys`

### Task 3: 候選與組字區

**Files:**
- Modify: `libchewing/src/editor/instant.rs`、`mod.rs`、`zhuyin_layout/mod.rs`、`zhuyin_layout/standard.rs`
- Create: `libchewing/src/editor/english_tests.rs`

**Interfaces:**
- Consumes: Task 1、2
- Produces:
  - `SyllableEditor::supports_english(&self) -> bool`，預設 `false`，只有 `Standard` 為 `true`。IBM 與精業有英文字母是聲調鍵，放在音節開頭會遺失，無法還原。
  - `SharedState.typed_keys: HashMap<Bopomofo, KeyboardEvent>`：每次接受注音鍵時記下「符號 → 按鍵」，更換鍵盤時清空。字母取自 `ksym`，所以 Dvorak 正確。
  - `InstantState.breaks: BTreeSet<usize>`：按空白鍵時的 `com.len()`。大於 `com.len()` 的在退格後移除；`remove_front` 時一起平移。
  - `Entry` 增加 `mixed: Option<Mixed>`，中文候選為 `None`。`Mixed { parts: Vec<Part>, end: usize }`，`end` 為涵蓋到第幾格。`Part { cells: Range<usize>, text: String, symbols: Vec<Symbol>, english: bool }`。
  - `fn cells(&self) -> (Vec<Cell>, BTreeSet<usize>, Vec<CellSource>)`；`enum CellSource { Key(KeyboardEvent), Symbol(Symbol) }`，供 Task 4 重新輸入。

候選順序，`E` 為含英文的整句，`C` 為純中文整句，`W` 為整段當成一個英文字：

| 情況 | 順序 |
|---|---|
| `split` 有結果 | `E`、`C`、句首的英文字（後面還有內容時）、中文的開頭詞 |
| 沒有結果，整段在詞表中或以大寫開頭 | `C`、`W`、中文的開頭詞 |
| 沒有結果，整段是其他字母（至少 2 個） | `C`、中文的開頭詞，`W` 插在索引 `min(candidates_per_page, 長度)` |
| 其他 | 與目前相同 |

文字相同的候選只留第一個。前後都是英文而且中間有斷點時，`E` 在中間放一個空格。全形模式以 `full_width_symbol_input` 轉換英文。

- [ ] **Step 1: 寫失敗的測試**（`english_tests.rs`）。`english_editor(words)` 沿用 `instant_editor`，另加入 37 個注音符號各一個單字的詞條，使每個按鍵都成立，與真實詞典相同。

  - `known_word_is_first`：`google` 的 `items[0] == "google"`，`items[1]` 為中文，`preedit == "google"`。
  - `chinese_word_wins_over_english`：詞典有「日子 ㄖˋ ㄗ˙」，`by` 的前兩項為 `日子`、`by`，`preedit == "ㄖ ㄗ"`。
  - `unknown_word_is_last_on_first_page`：`candidates_per_page = 3`，輸入 `xqzrv`，`items.last() == Some("xqzrv")` 且 `items.len() == 4`；其他候選與 `SyllableEditor` 不支援英文時相同。
  - `english_inside_a_sentence`：「今天 ㄐㄧㄣ ㄊㄧㄢ」「改期 ㄍㄞˇ ㄑㄧˊ」，`rup wu0 meetinge93fu6` 的 `items[0] == "今天meeting改期"`，`preedit == "ㄐㄧㄣ ㄊㄧㄢmeetingㄍㄞˇ ㄑㄧˊ"`。
  - `first_letter_absorbed_by_previous_syllable`：「我 ㄨㄛˇ」，`j` 後接 `iphone`，`items[0]` 以 `iphone` 結尾，因為 `i` 原本會併入 ㄨㄛ。
  - `space_between_english_words_is_kept`：`good morning` → `good morning`；`good  morning`（兩個空格）結果相同；`good ` 後面沒有內容時為 `good`。
  - `dvorak_uses_visible_letters`：以 `DVORAK_MAP` 產生 `google` 的事件，`items[0] == "google"`。
  - `other_layouts_are_unchanged`：`Ibm` 鍵盤輸入 `google`，候選中沒有英文。
  - `fullwidth_mode_outputs_fullwidth`：`items[0] == "ｇｏｏｇｌｅ"`。
  - `highlight_survives_space`：反白移到第二項後按空白鍵，若候選文字不變則反白不變。

- [ ] **Step 2: 執行** `cargo test --lib english_tests`，Expected: 全部失敗。
- [ ] **Step 3: 實作**。中文段以 `google_key_press` 相同的規則重新組成音節：把它改成可以指定 `SyllableEditor` 的函式，兩邊共用，不可複製一份。`Content` 加入 `breaks`。只有 `split` 有結果時才多做一次轉換。`recompute_instant` 與 `computed_for` 的行為不變。
- [ ] **Step 4: 執行** `cargo test --lib`，Expected: 新測試與原有的 305 個都通過。
- [ ] **Step 5: Commit** `feat: offer English words as instant candidates`

### Task 4: 確認、復原與中斷

**Files:**
- Modify: `libchewing/src/editor/instant.rs`、`mod.rs`、`english_tests.rs`

**Interfaces:**
- Consumes: `Mixed`、`CellSource`
- Produces: `Confirmed` 增加 `restore: Option<Vec<CellSource>>`；`fn confirm_mixed(&mut self, entry: Entry)`；`fn replay(&mut self, cells: &[CellSource])`。

行為：候選涵蓋全部的格時直接 `commit_text`。否則把涵蓋的部分改寫成 `parts` 的符號（中文音節加上手動選字，英文為一個文字符號），推入一筆 `Confirmed`，其餘的格重新輸入。退格復原時移除這些符號，再重新輸入 `restore` 的格。

- [ ] **Step 1: 寫失敗的測試**

  - `enter_commits_english`：`google`、Enter → `display_commit() == "google"`，組字區清空。
  - `leading_english_is_confirmed_then_rest_converts`：`googlee93fu6` 選「google」確認後，`preedit == "googleㄍㄞˇ ㄑㄧˊ"`、`confirmed_len == 6`，再按 Enter 送出 `google改期`。
  - `backspace_restores_confirmed_english`：承上，刪完後面的注音後再按一次退格，`preedit` 回到 `google`，`items[0] == "google"`，`confirmed_len == 0`；再按一次為 `googl`。
  - `backspace_reevaluates`：`meetingx` 按退格後 `items[0] == "meeting"`。
  - `choosing_chinese_keeps_it`：`google` 選 `C` 後送出 `C` 的文字。
  - `interrupted_text_contains_english`：`rup wu0 meeting` 的 `instant_final_text() == Some("今天meeting")`。
  - `long_input_with_english_is_confirmed`：英文後接 31 個音節，最前面的部分自動確認，全部文字送出後英文仍在且順序正確。
  - `add_phrase_with_english_is_refused`：`google` 後按 Ctrl＋2，回傳 `Bell` 並有提示，詞庫不變。
  - `english_is_not_sent_to_remote`：`GoogleEngine` 下輸入 `google`，`FakeConverter` 沒有收到要求。

- [ ] **Step 2: 執行** `cargo test --lib english_tests`，Expected: 新測試失敗。
- [ ] **Step 3: 實作**。`accepts_remote` 在第一個候選含英文時為假。`settle_instant` 的自動確認改為可處理 `mixed` 的第一個 `Part`。`last_characters` 在第一個候選含英文時回傳 `None`。
- [ ] **Step 4: 執行** `cargo test --lib`，Expected: 全部通過。
- [ ] **Step 5: Commit** `feat: confirm and undo English candidates`

### Task 5: Shift＋字母

**Files:**
- Modify: `libchewing/src/editor/instant.rs`、`english_tests.rs`；`windows-chewing-tsf/tip/src/text_service/chewing.rs`、`preedit.rs`

**Interfaces:**
- Produces: `instant::next` 在中文模式、`supports_english()`、`!easy_symbol_input` 且 Shift＋英文字母（沒有 Ctrl、Alt）時，結束目前的音節並加入該字母的文字符號，組字區空白時也一樣。`preedit.rs` 新增 `pub(super) fn keeps_shift_letter(editor: &Editor, evt: &KeyboardEvent) -> bool`。
- `confirm_leading_symbols` 不再自動確認英文字母。開頭有字母時，開頭詞的查詢從字母之後開始，候選文字包含字母，所以「T恤」與「T需」都選得到。

- [ ] **Step 1: 寫失敗的測試**（libchewing）

  - `capital_word_is_english`：Shift＋`C`、`laude` → `items[0] == "Claude"`，Enter 送出 `Claude`。
  - `capital_before_chinese`：詞典有「需 ㄒㄩ」「恤 ㄒㄩˋ」，`T`、`vm` 的 `items[0]` 為 `T` 加中文，`items[1] == "Tvm"`，而且可選到並送出 `T恤`。`T`、`vm4` 的 `items[0] == "T恤"`。
  - `capital_alone_commits_on_enter`：`A` 後 `preedit == "A"`，Enter 送出 `A`。
  - `capital_after_chinese`：`ji3` 後 Shift＋`Claude`（其餘小寫）→ `items[0] == "我Claude"`。
  - `english_mode_is_unchanged`：`LanguageMode::English` 而且組字區空白時，Shift＋`A` 仍直接送出 `A`。
  - `easy_symbols_still_work`：`easy_symbol_input = true` 時行為與修改前相同。

- [ ] **Step 2: 執行** `cargo test --lib english_tests`，Expected: 新測試失敗。實作後 `cargo test --lib`，Expected: 全部通過。
- [ ] **Step 3: 寫失敗的測試**（`preedit.rs`）`shift_letter_goes_to_editor_only_in_instant_mode`：即時候選＋標準鍵盤為真；一般模式、許氏鍵盤、非字母、英文模式為假。
- [ ] **Step 4: 實作**。`chewing.rs` 計算 `momentary_english_mode` 時，`keeps_shift_letter` 為真就不切換成英文模式；字母大小寫仍依 `upper_case_with_shift`。
- [ ] **Step 5: 執行** `cargo test -p chewing_tip --target x86_64-pc-windows-msvc`，Expected: 全部通過。兩個 repo 各自 Commit `feat: start an English word with a shifted letter`

### Task 6: 記住選過的字

**Files:**
- Create: `libchewing/src/user/english.rs`
- Modify: `libchewing/src/user/mod.rs`、`editor/mod.rs`、`editor/instant.rs`、`english_tests.rs`

**Interfaces:**
- Produces:

```rust
/// 使用者選過的英文字。檔案每行一個字，`-字` 代表忘記，後面的行優先。
#[derive(Debug, Default)]
pub struct ChosenWords { /* path: Option<PathBuf>, words: BTreeSet<String>, modified: Option<SystemTime> */ }
impl ChosenWords {
    pub fn open(path: Option<PathBuf>) -> ChosenWords; // 讀不到時為空，不回報錯誤
    pub fn contains(&self, word: &str) -> bool;        // 不分大小寫
    pub fn add(&mut self, word: &str);
    pub fn remove(&mut self, word: &str);
    pub fn reload_if_changed(&mut self);
}
```

檔名 `english_words.txt`，放在 `user_datadir`。寫入一律用附加模式，一次寫入一整行，不重寫整個檔案，所以多個程式不會互相覆蓋。忽略不是 2～30 個英文字母的行。

- [ ] **Step 1: 寫失敗的測試**（`user/english.rs`，用 `tempfile`）：`remembers_across_instances`、`forgets`、`two_instances_do_not_overwrite_each_other`（各開一個、各加一個字，重新開啟後兩個都在）、`bad_lines_are_ignored`（含非 UTF-8 位元組）、`missing_or_read_only_file_is_harmless`、`reloads_when_file_changes`。
- [ ] **Step 2: 寫失敗的測試**（`english_tests.rs`）
  - `choosing_second_makes_it_first`：`by` 選英文送出後，再打 `by`，`items[0] == "by"`。
  - `choosing_chinese_forgets`：承上，改選「日子」送出後，再打 `by`，`items[0] == "日子"`。
  - `unknown_word_is_remembered`：`xqzrv` 選過後排第一，也能在句中切出。
  - `first_choice_is_not_recorded`：`google` 直接 Enter，檔案不存在或內容不變。
  - `learning_can_be_disabled`：`auto_learn_user_history = false` 或 `disable_auto_learn_phrase = true` 時不寫入，但已記住的仍有效。
- [ ] **Step 3: 執行** `cargo test --lib english`，Expected: 新測試失敗。
- [ ] **Step 4: 實作**。組字區從空白開始輸入第一個鍵時呼叫 `reload_if_changed`。確認 `W` 且它不是第一個候選時記住；第一個候選含有選過的字，而使用者選了 `C` 時忘記那些字。
- [ ] **Step 5: 執行** `cargo test --lib`，Expected: 全部通過。**Commit** `feat: remember chosen English words`

### Task 7: 量測與亂數測試

**Files:**
- Modify: `libchewing/examples/instant_eval.rs`、`instant_tests.rs`（亂數測試）
- Create: `libchewing/examples/instant_eval_english.txt`（SCOWL 10 級，3,972 字，註明來源）

- [ ] **Step 1: 亂數測試**。`random_keys_keep_invariants` 改用每個符號都成立的詞典，按鍵加入 26 個小寫字母、Shift＋字母、空白與 Dvorak。另外維護一份「應有的按鍵」，每步檢查由 `cells()` 還原的內容與它一致；Enter 送出的文字等於反白的文字。以 `CHEWING_FUZZ_SEEDS=0,800` 執行，Expected: 無錯。
- [ ] **Step 2: 擴充 `instant_eval`**：`--english` 輸出英文字排第一、第二的比例；`--mixed` 輸出亂數連接 4 個中文詞（固定種子，5,000 句）時誤認出英文的比例，以及打字途中第一個候選暫時含英文的按鍵比例；`--latency` 增加「英文後接 25 音節」。
- [ ] **Step 3: 執行並比對**，使用 `C:\Program Files\ChewingTextService\Dictionary` 與 `<詞表目錄>\common-words.tsv`：

| 項目 | Expected |
|---|---|
| 中文不打聲調，第一名／前五名 | ≥ 85.8%／98.3% |
| 中文只打聲母，第一名 | ≥ 19.5% |
| SCOWL 10 級英文字排第一（試算 98.7%） | ≥ 98%，其餘排第二 |
| 連打 4 個中文詞誤認（試算 0.5～0.6%） | < 1% |
| 打中文單一詞途中含英文的按鍵（試算 0%） | < 0.1% |
| 速度：13 音節以內（中位數／第 95 百分位） | ≤ 5／16 ms |
| 速度：30 音節不打聲調 | ≤ 25／35 ms |
| 速度：30 音節只打聲母、英文後接 25 音節 | ≤ 60／80 ms |

- [ ] **Step 4: Commit** `test: measure mixed English input`

### Task 8: 文件與安裝檔

**Files:**
- Modify: `windows-chewing-tsf/README.md`、`CHANGELOG.md`、`libchewing/NEWS`、`docs/superpowers/plans/2026-12-15-google-engine-phase2-windows.md`、版本檔

- [ ] **Step 1: 文件**：說明規則、大寫字母、空白鍵、記住與忘記、`english_words.txt` 的位置、SCOWL 來源與授權、只支援標準排列。第二階段計畫加註：第一個候選含英文時不送出遠端要求；日後要改成只送中文段。
- [ ] **Step 2: 全部測試**：libchewing `cargo test`；tsf `cargo test -p chewing_tip -p chewing_tip_core`；`cargo check --target i686-pc-windows-msvc`；preferences `npm test`、`npm run build`。Expected: 全部通過。
- [ ] **Step 3: 最終審查**（executing-plans 規定），修正 Critical 與 Important。
- [ ] **Step 4: 建置安裝檔**：`CARGO_BUILD_JOBS=4`，`build-installer-x64.ps1 -UpdateVersion -ComponentsDir E:\Works\rust_project\windows-chewing-tsf\build\installer`。解開 MSI 確認 DLL 版本與設定程式。提交版本檔。若「配色跟隨 Windows」也已核准，先完成它，再一起建置。
- [ ] **Step 5: 請使用者確認後安裝**，並附手動驗證清單：

| 操作 | 預期 |
|---|---|
| `google`、Enter | 送出 `google` |
| `by` | 先「日子」再 `by`；選過 `by` 之後排第一 |
| 今天＋`meeting`＋改期 | 一次送出「今天meeting改期」 |
| Shift＋`C`、`laude` | `Claude` 排第一 |
| Shift＋`T`、ㄒㄩˋ | 「T恤」排第一 |
| `good morning` | 保留中間的空格 |
| 打英文到一半按 Alt＋Tab | 留下英文，不是注音 |
| 在記事本選過的字，到 Chrome 再打 | 排第一 |

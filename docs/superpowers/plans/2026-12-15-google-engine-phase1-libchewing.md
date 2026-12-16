# Google 選字引擎第一階段（libchewing 核心）實作計畫

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal：** 讓 libchewing 能以 Google 拼音端點決定整句用字、注音可省略聲調，並在沒有網路時照常使用本機結果。

**Architecture：** 核心 crate `chewing` 新增 `conversion::remote` 模組（音節轉拼音、分段、合併、快取）與 `GoogleEngine`，只透過 `RemoteConverter` trait 收發，不含網路程式。新 crate `chewing-cloud` 實作 HTTPS 用戶端。任務 1～5 先完成同步的轉換流程並過準確度門檻，任務 6 之後才做非同步部分。

**Tech Stack：** Rust 2024（MSRV 1.95）、`ureq` 3.6、`serde_json`、`cargo test`。

**Spec：** `E:\Works\rust_project\windows-chewing-tsf\docs\superpowers\specs\2026-12-15-google-conversion-engine-design.md`

## Global Constraints

- 程式庫位置：`E:\Works\rust_project\libchewing`（master `b26beb37`），在新分支 `feat/google-engine` 開發。只在本機 commit，不 push。
- 核心 crate `chewing` 不得新增任何相依套件。網路程式只放在 `chewing-cloud`。
- 程式碼註解使用繁體中文與台灣用詞。縮排沿用該專案的 rustfmt 設定（4 空白）。
- 既有引擎（Simple／Chewing／Fuzzy）的行為不得改變。每個任務結束時 `cargo test -p chewing -p chewing_capi -p chewing-cli` 都要全過（基準：chewing 153 通過、1 忽略）。
- 單元測試不得連網。只有任務 5、11 的評測工具會連線，而且只送題庫內容。
- 一段最多 20 個音節，前文最多 10 個字，端點代碼 `zh-hant-t-i0-pinyin`。
- 記錄檔不得出現注音、拼音、前文或轉換結果，只能記狀態碼、耗時與音節數。
- commit 訊息結尾加上 `Co-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>`。

## Review Focus

1. 停一陣子後再打字：伺服器已關閉閒置連線，第一句仍應得到 Google 結果，不應算成失敗。→ 任務 10 `stale_connection_is_retried_once`
2. 游標移到句子中間插字：其他字的位置不可錯位，舊回應不可套到新內容。→ 任務 7 `insert_in_middle_keeps_alignment`
3. 中英數字、標點混打，以及一個符號含多個字元：每個字都要對應到正確的音節。→ 任務 3 `merge_keeps_symbols_in_place`、`multi_grapheme_symbol_falls_back_to_local`
4. 使用者詞庫有字數與音節數不同的縮寫詞（短打詞彙）：不可用來覆蓋 Google 結果，否則後面全部錯位。→ 任務 3 `user_phrase_with_unequal_length_is_ignored`
5. 打字速度快過網路：未送出的舊請求要捨棄，最後停下來時畫面應收斂到最新一句的結果。→ 任務 10 `burst_sends_only_latest`

## 檔案結構

| 檔案（相對於 libchewing） | 職責 |
|---|---|
| `src/conversion/remote/mod.rs` | `RemoteRequest`、`RemoteReply`、`RemoteConverter`，模組匯出 |
| `src/conversion/remote/pinyin.rs` | 音節轉漢語拼音 |
| `src/conversion/remote/segment.rs` | 分段、前文、產生請求 |
| `src/conversion/remote/merge.rs` | 驗證、自訂詞、切詞、合併成 `Outcome` |
| `src/conversion/remote/store.rs` | 快取、查詢中清單、收件匣 |
| `src/conversion/remote/engine.rs` | `GoogleEngine` |
| `src/conversion/remote/testing.rs` | `#[cfg(test)]` 共用測試資料 |
| `src/conversion/remote/testdata/syllables.tsv` | 音節與拼音標準答案 |
| `src/editor/mod.rs` | 引擎種類、按鍵、送出、選字等整合 |
| `src/editor/google_tests.rs` | `#[cfg(test)]` 編輯器整合測試 |
| `src/editor/zhuyin_layout/*.rs` | 省略聲調的能力宣告與切音節判斷 |
| `chewing-cloud/src/{lib,protocol,fetcher,breaker,client}.rs` | 協定、同步查詢、斷路器、非同步用戶端 |
| `chewing-cloud/examples/ime_eval.rs`、`chewing-cloud/testdata/ime_eval.tsv` | 評測工具與題庫 |

本計畫資料夾附兩份已驗證的資料，任務中會複製使用：

- `2026-12-15-syllable-pinyin.tsv`：詞庫中全部 437 種音節與拼音。424 種已向端點確認；
  其餘 13 種極罕用（如 ㄆㄨㄥ、ㄏㄨㄜ），查不到時由本機結果處理。
- `2026-12-15-ime-eval-seed.tsv`：60 句題庫（句子、注音），讀音已與詞庫核對。

---

### Task 1：音節轉拼音

**Files：**
- Create：`src/conversion/remote/mod.rs`、`src/conversion/remote/pinyin.rs`、`src/conversion/remote/testdata/syllables.tsv`（複製 `2026-12-15-syllable-pinyin.tsv`）
- Modify：`src/conversion/mod.rs`（`pub mod remote;`）

**Interfaces：**
- Produces：`pub fn to_pinyin(syl: Syllable) -> Option<String>`（`conversion::remote::to_pinyin`）。忽略聲調；空音節或只有聲調時回傳 `None`。

- [ ] **Step 1：建立分支** `git switch -c feat/google-engine`
- [ ] **Step 2：寫會失敗的測試**（`pinyin.rs` 的 `mod tests`）

```rust
#[test]
fn matches_golden_table() {
    // include_str!("testdata/syllables.tsv")，每行「注音\t拼音」
    for (zhuyin, pinyin) in rows() {
        assert_eq!(Some(pinyin), to_pinyin(zhuyin.parse().unwrap()).as_deref(), "{zhuyin}");
    }
    assert_eq!(437, rows().count());
}
#[test]
fn ignores_tone() {
    assert_eq!(Some("hao".into()), to_pinyin(syl![H, AU, TONE3]));
}
#[test]
fn empty_or_tone_only_is_none() {
    assert_eq!(None, to_pinyin(Syllable::new()));
    assert_eq!(None, to_pinyin(syl![TONE4]));
}
#[test]
fn every_combination_is_ascii_or_none() {
    // 窮舉 21+1 聲母 × 3+1 介音 × 13+1 韻母：不得 panic，結果只含 a-z 且不為空
}
#[test]
fn round_trips_through_hanyu_pinyin_layout() {
    // 把拼音逐鍵餵給 Pinyin::hanyu() 再按空白，read() 去掉聲調後應等於原音節。
    // 只有聲母的音節略過。不符者必須列在 const AMBIGUOUS: &[&str]，每筆註明原因。
    // AMBIGUOUS 超過 20 筆代表轉換有錯，要先查明。
}
```

- [ ] **Step 3：執行** `cargo test -p chewing remote::pinyin`，預期編譯失敗（找不到 `to_pinyin`）。
- [ ] **Step 4：實作 `to_pinyin`**：聲母與韻母各用一個 `match`，零聲母另用一個 `match`。不規則音節以標準答案表為準（例如 ㄝ→`ei`、ㄧㄜ→`ye`、ㄈㄨㄥ→`feng`、ㄌㄩㄢ→`luan`）。
- [ ] **Step 5：執行同一指令**，預期全過。
- [ ] **Step 6：Commit** `feat(remote): convert syllables to hanyu pinyin`

---

### Task 2：Google 引擎種類與省略聲調的按鍵處理

此時 `GoogleEngine` 的轉換暫時等同模糊引擎，先把輸入行為做對。

**Files：**
- Modify：`src/editor/mod.rs`（`ConversionEngineKind`、`set_editor_options`、`EnteringSyllable::next`）、`src/editor/selection/phrase.rs:25-39`、`src/editor/zhuyin_layout/mod.rs:202-222`、同目錄 `standard.rs`／`et.rs`／`ibm.rs`／`ginyieh.rs`
- Modify：`capi/src/public.rs`（`GOOGLE_CONVERSION_ENGINE: c_int = 3`）、`capi/src/io.rs:430`（`get_int` 的 match 補上；`set_int` 這一階段仍不接受 3）
- Create：`src/editor/google_tests.rs`、`src/conversion/remote/testing.rs`

**Interfaces：**
- Produces：
  - `ConversionEngineKind::GoogleEngine`
  - `impl ConversionEngineKind { pub fn lookup_strategy(self) -> LookupStrategy }`：Simple／Chewing 為 `Standard`，Fuzzy／Google 為 `FuzzyPartialPrefix`。三處既有 `match` 改用它。
  - `SyllableEditor::supports_toneless(&self) -> bool`（預設 `false`；Standard、Et、Ibm、GinYieh 為 `true`）
  - `SyllableEditor::starts_new_syllable(&self, key: KeyboardEvent) -> bool`：從 `fuzzy_key_press` 抽出既有判斷，`fuzzy_key_press` 改為呼叫它，行為不變。
  - `testing::words(entries: &[(&str, &str)]) -> (StringTable, StaticDict)`：參數為（詞, 以空白分隔的注音），同時供 `conversion` 與 `editor` 測試使用。
  - `google_tests::google_editor(words, user_words) -> Editor` 與 `google_tests::type_keys(&mut Editor, &str)`（`' '` 為空白鍵、`'\n'` 為 Enter、`'\t'` 為 Tab，其餘走 `map_ascii(&QWERTY_MAP, _)`）。

Google 引擎的按鍵規則（`EnteringSyllable`）：

1. 鍵盤不支援省略聲調時使用 `key_press`。
2. 支援時，下列任一成立就要切開：`starts_new_syllable(key)`，或加上這個非聲調鍵後的音節在詞庫以模糊比對查無結果。
3. 要切開但目前音節本身查無結果時：維持原狀，回應 `Bell`。
4. Enter 等同空白鍵：音節有效就收進組字區並回到 `Entering`（不送出）；無效則保留注音並回應 `Bell`。

- [ ] **Step 1：寫會失敗的測試**（`google_tests.rs`；測試詞庫至少包含用到的字）

```rust
#[test] fn toneless_typing_splits_syllables() {
    // 你 ㄋㄧˇ、好 ㄏㄠˇ、你好
    type_keys(&mut ed, "sucl "); assert_eq!("你好", ed.display());
}
#[test] fn impossible_merge_splits_immediately() {
    // 只 ㄓˇ、要 ㄧㄠˋ、只要；ㄓ＋ㄧ 不存在
    type_keys(&mut ed, "5ul "); assert_eq!("只要", ed.display());
}
#[test] fn valid_merge_stays_merged_until_space() {
    // 是 ㄕˋ、我 ㄨㄛˇ、說 ㄕㄨㄛ
    type_keys(&mut ed, "gji "); assert_eq!(1, ed.len());
    ed.clear();
    type_keys(&mut ed, "g ji "); assert_eq!(2, ed.len());
}
#[test] fn unknown_syllable_is_not_dropped() {
    // 詞庫沒有任何 ㄈ 開頭的字
    type_keys(&mut ed, "z1");
    assert_eq!("ㄈ", ed.syllable_buffer_display());
    assert_eq!(EditorKeyBehavior::Bell, ed.last_key_behavior());
}
#[test] fn enter_converts_first_then_commits() {
    type_keys(&mut ed, "sucl\n");
    assert_eq!("你好", ed.display()); assert_eq!("", ed.display_commit());
    type_keys(&mut ed, "\n"); assert_eq!("你好", ed.display_commit());
}
#[test] fn enter_on_unknown_syllable_keeps_bopomofo() {
    type_keys(&mut ed, "z\n");
    assert_eq!("ㄈ", ed.syllable_buffer_display()); assert!(ed.is_empty());
    assert_eq!(EditorKeyBehavior::Bell, ed.last_key_behavior());
}
#[test] fn hsu_layout_requires_explicit_end_key() {
    // 新 ㄒㄧㄣ；許氏按鍵 c e n 空白，不可在 n 提早切開
    assert_eq!(1, ed.len()); assert_eq!("新", ed.display());
}
#[test] fn fuzzy_engine_enter_still_outputs_bopomofo() {
    // ConversionEngineKind::FuzzyChewingEngine，"su\n" 仍得到 ㄋㄧ 兩個符號
}
```

- [ ] **Step 2：執行** `cargo test -p chewing google_tests`，預期編譯失敗（沒有 `GoogleEngine`）。
- [ ] **Step 3：依上述規則實作。**
- [ ] **Step 4：執行** `cargo test -p chewing -p chewing_capi -p chewing-cli`，預期全過。
- [ ] **Step 5：Commit** `feat(editor): add google engine kind with toneless typing`

---

### Task 3：分段、驗證與合併

**Files：**
- Create：`src/conversion/remote/segment.rs`、`src/conversion/remote/merge.rs`
- Modify：`src/conversion/remote/mod.rs`、`src/editor/mod.rs`

**Interfaces：**
- Consumes：`to_pinyin`、`testing::words`
- Produces：

```rust
// mod.rs
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RemoteRequest { pub pinyin: Vec<String>, pub context: String }

// segment.rs
pub(crate) const MAX_CHUNK: usize = 20;
pub(crate) const MAX_CONTEXT: usize = 10;
/// 需要查詢的音節範圍，依位置排序
pub(crate) fn chunks(comp: &Composition) -> Vec<Range<usize>>;
/// chars 為每個符號目前顯示的字。單一音節且無前文，或有音節無法轉拼音時回傳 None
pub(crate) fn request_for(comp: &Composition, chars: &[String], range: &Range<usize>) -> Option<RemoteRequest>;

// merge.rs
/// 回傳的文字可以只涵蓋請求的前幾個音節（最長前綴）
pub(crate) type Lookup<'a> = &'a dyn Fn(&RemoteRequest) -> Option<String>;
/// 每個符號對應一個字；字數與符號數不一致時回傳 None
pub(crate) fn chars_of(outcome: &Outcome, comp: &Composition) -> Option<Vec<String>>;
pub(crate) fn merge(local: Vec<Outcome>, ctx: ConvertCtx<'_>, comp: &Composition,
                    prefer_user: bool, lookup: Lookup<'_>) -> Vec<Outcome>;

// editor/mod.rs：評測專用，不改變編輯器狀態
#[doc(hidden)]
pub fn evaluate_remote(&self, fetch: &dyn Fn(&RemoteRequest) -> Option<String>) -> Vec<Outcome>;
```

`merge` 的步驟（順序不可更動）：

1. 取 `local[0]` 的 `chars_of`。為 `None` 時（縮寫詞展開、多字元符號）原樣回傳 `local`。
2. 由左到右處理每一段：用**目前已合併的字**算前文並產生請求，以 `lookup` 取得文字。文字有 n 個字（1 ≤ n ≤ 段長），且前 n 個字都能在詞庫以該音節模糊查到，才覆蓋這 n 個字；否則整段維持本機。
3. 沒有任何一段被覆蓋時，原樣回傳 `local`。
4. `prefer_user` 為真時，在每個連續的可查詢音節區內套用使用者詞庫：長度 2 以上、字數等於音節數、`boost >= 0`；從左到右，同起點取最長，再取 `boost` 最高。
5. 每個音節區以動態規劃切成詞數最少的詞（單詞上限 `SyllableVec::MAX_LEN`，同詞數時前面的詞較長者優先，查不到的字自成一詞）。已選取範圍與非音節符號各自成為一個 `Interval`，再套用 `chewing.rs` 的 `glue_fn`（改為 `pub(super)`）。
6. 回傳 `[合併結果] + 文字不同的本機結果`。合併結果的 `cost` 沿用 `local[0].cost`。

`chunks` 的切點：非音節符號、任何 `Selection`（`Manual` 與 `Auto`）、`Gap::Break`、每滿 20 個音節。
前文：從段首往左取連續的中文字（Unicode 漢字區塊），最多 10 個，會跨過段界與已選取的字。

- [ ] **Step 1：寫 `segment.rs` 的測試**

```rust
#[test] fn splits_at_symbols_selections_and_breaks() { /* 3 音節＋","＋2 音節 → [0..3, 4..6]；選取 1..2 → [0..1, 2..3, 4..6]；索引 5 設 Break → [0..3, 4..5, 5..6] */ }
#[test] fn splits_every_twenty_from_run_start() { /* 45 音節 → [0..20, 20..40, 40..45] */ }
#[test] fn context_is_limited_and_stops_at_non_han() {
    // 左側顯示 12 個漢字 → 取最近 10 個；左側為「好a」→ 空字串
}
#[test] fn lone_syllable_without_context_is_skipped() { /* None；有前文時為 Some */ }
```

- [ ] **Step 2：寫 `merge.rs` 的測試**

```rust
#[test] fn replaces_text_when_valid() { /* 本機「在試試看」、回傳「再試試看」→ 第 0 筆為「再試試看」，第 1 筆為本機 */ }
#[test] fn rejects_wrong_length() { /* 回傳字數比音節多 → 全部維持本機 */ }
#[test] fn rejects_tone_mismatch() { /* 使用者輸入 ㄇㄞˇ，回傳「賣」→ 維持本機 */ }
#[test] fn accepts_any_tone_when_toneless() { /* 輸入 ㄇㄞ，回傳「賣」→ 採用 */ }
#[test] fn prefix_covers_only_leading_syllables() { /* 4 音節、回傳 2 字 → 後 2 字為本機 */ }
#[test] fn manual_selection_is_never_overwritten() { /* lookup 收到的請求不含選取範圍，輸出保留選的字 */ }
#[test] fn context_uses_already_merged_text() { /* 第二段請求的 context 為第一段合併後的字 */ }
#[test] fn user_phrase_wins_only_when_enabled() { /* 自訂詞「王曉明」、回傳「王小明」：prefer_user 真→王曉明，假→王小明 */ }
#[test] fn user_phrase_with_unequal_length_is_ignored() {}
#[test] fn banned_or_negative_user_phrase_is_ignored() {}
#[test] fn merge_keeps_symbols_in_place() { /* 「今天 a1，天氣」的英數標點位置不變，各 Interval 首尾相接且涵蓋全部 */ }
#[test] fn multi_grapheme_symbol_falls_back_to_local() {}
#[test] fn splits_into_fewest_words() { /* 今天＋天氣，不是 今＋天天＋氣 */ }
```

- [ ] **Step 3：執行** `cargo test -p chewing remote`，預期編譯失敗。
- [ ] **Step 4：實作三個檔案的介面。** 查詞前先以 `StringTable::get_wid` 過濾，查不到就不呼叫 `dict.lookup`。
- [ ] **Step 5：執行** `cargo test -p chewing`，預期全過。
- [ ] **Step 6：Commit** `feat(remote): segment input and merge remote text`

---

### Task 4：chewing-cloud 協定與同步查詢

**Files：**
- Create：`chewing-cloud/Cargo.toml`、`chewing-cloud/src/lib.rs`、`protocol.rs`、`fetcher.rs`
- Modify：根目錄 `Cargo.toml`（`members` 加入 `chewing-cloud`）

相依套件：`chewing`（workspace）、`log`、`serde_json = "1"`、
`ureq = { version = "3.6.0", default-features = false, features = ["native-tls-no-default", "win-system-proxy"] }`。
已實測此組合可用系統憑證庫連線並沿用連線，設定方式為
`TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier)`、
`http_status_as_error(false)`、`timeout_global(Some(timeout))`、User-Agent `Mozilla/5.0`。

**Interfaces：**
- Consumes：`chewing::conversion::remote::RemoteRequest`
- Produces：

```rust
pub const ENDPOINT: &str = "https://inputtools.google.com/request";
pub const INPUT_METHOD: &str = "zh-hant-t-i0-pinyin";
#[derive(Debug, Clone)]
pub struct GoogleClientConfig { pub endpoint: String, pub timeout: Duration } // Default：ENDPOINT、1 秒
#[derive(Debug)]
pub enum FetchError { Network, Blocked(u16), Protocol }  // Blocked 為 403／429，其他非 200 為 Protocol
pub struct Fetcher;
impl Fetcher {
    pub fn new(config: &GoogleClientConfig) -> Fetcher;
    /// Ok(None)：端點沒有可用候選，或字數與音節數不同
    pub fn fetch(&self, req: &RemoteRequest) -> Result<Option<String>, FetchError>;
}
pub(crate) fn build_text(req: &RemoteRequest) -> String;
pub(crate) fn parse_reply(body: &str, syllables: usize) -> Result<Option<String>, FetchError>;
```

- [ ] **Step 1：寫會失敗的測試**

```rust
#[test] fn text_without_context() { assert_eq!("jin'tian", build_text(&req(&["jin", "tian"], ""))); }
#[test] fn text_with_context_is_percent_encoded_once() {
    assert_eq!("|%E8%80%83,shi", build_text(&req(&["shi"], "考")));
}
#[test] fn parses_top_candidate() {
    let body = r#"["SUCCESS",[["jin'tian",["今天","今"],[],{"matched_length":[8,3]}]]]"#;
    assert_eq!(Some("今天".into()), parse_reply(body, 2).unwrap());
}
#[test] fn length_mismatch_and_empty_are_none() { /* 候選「yeti」配 2 音節 → None；候選 [] → None */ }
#[test] fn garbage_is_protocol_error() { /* "<html>"、["INVALID_INPUT_METHOD_NAME"] → Protocol */ }
#[test] fn fetch_sends_expected_query() {
    // 以 TcpListener 建立本機假伺服器：檢查查詢參數 text/itc/num=1/cp=0/cs=1/ie/oe 的值，
    // 且請求沒有 Cookie 標頭
}
#[test] fn status_codes_are_mapped() { /* 429→Blocked(429)、403→Blocked(403)、500→Protocol、不回應→Network */ }
```

假伺服器放在 `chewing-cloud/src/test_server.rs`（`#[cfg(test)]`），任務 10 會沿用：
`TestServer::start(responses: Vec<Reply>) -> TestServer`、`url(&self) -> String`、`requests(&self) -> Vec<String>`，
其中 `enum Reply { Status(u16, &'static str), Hang, CloseBeforeReply, Echo }`。
`Echo` 依收到的音節數回傳同樣數量的「中」。

- [ ] **Step 2：執行** `cargo test -p chewing-cloud`，預期編譯失敗。
- [ ] **Step 3：實作。** 前文的百分號編碼自行處理 UTF-8 位元組，不另加套件。
- [ ] **Step 4：執行同一指令**，預期全過。
- [ ] **Step 5：Commit** `feat(cloud): add google input tools protocol and fetcher`

---

### Task 5：評測工具與準確度門檻

**Files：**
- Create：`chewing-cloud/examples/ime_eval.rs`、`chewing-cloud/testdata/ime_eval.tsv`

**Interfaces：**
- Consumes：`Editor::evaluate_remote`、`Fetcher`
- 指令：`cargo run --release -p chewing-cloud --example ime_eval -- --dict <目錄> [--cases <tsv>] [--check] [--verbose]`

- [ ] **Step 1：建立題庫。** 以 `2026-12-15-ime-eval-seed.tsv` 的 60 句為開頭，補到 200 句以上。新增句子平均涵蓋：日常對話、工作與公文、科技用語、地名與新聞、的／得／地與再／在、含台灣特有讀音。注音使用台灣讀音，不寫連讀變調：「一」一律寫 ㄧ，「不」一律寫 ㄅㄨˋ。**題庫要在跑任何引擎之前定稿並 commit**，之後只能修正讀音錯誤，不能因為答錯而換句子。
- [ ] **Step 2：實作 `--check`**：每句字數等於音節數，且每個字在 `static_dict.bin` 中確實有該讀音；不符時列出並以非零結束碼結束。
- [ ] **Step 3：執行 `--check`**，`--dict` 用 `E:\Works\rust_project\windows-chewing-tsf\build\installer\Dictionary`，預期顯示 0 筆不符。
- [ ] **Step 4：Commit** `test(cloud): add input method evaluation sentences`
- [ ] **Step 5：實作評測。** 使用者資料指向新建的空白暫存目錄並關閉學習。題庫注音轉成標準鍵盤按鍵後逐鍵輸入：
  - 有聲調：每音節含聲調鍵，一聲用空白鍵。比較 `ChewingEngine` 與 `GoogleEngine`。
  - 無聲調：整句連續輸入，不分隔，最後按一次空白鍵。比較 `FuzzyChewingEngine` 與 `GoogleEngine`。
  - Google 結果以 `evaluate_remote` 搭配 `Fetcher` 取得，每次請求間隔 50 ms。
  - 她／它／牠／祂視同他，妳視同你。輸出各模式整句與單字正確率，`--verbose` 列出錯句。任何請求失敗都要計數並顯示。
- [ ] **Step 6：執行評測**，確認請求失敗數為 0，把完整輸出存成 `chewing-cloud/testdata/ime_eval-result.md`。
- [ ] **Step 7：門檻檢查**
  - 無聲調：Google 整句正確率 **高於** `FuzzyChewingEngine`。
  - 有聲調：Google 整句正確率 **不低於** `ChewingEngine`。
  - 任一項未達標就**停止整個計畫並回報使用者**，不要調整題庫或門檻。
- [ ] **Step 8：Commit** `test(cloud): add input method evaluation tool`

---

### Task 6：快取與 GoogleEngine

**Files：**
- Create：`src/conversion/remote/store.rs`、`src/conversion/remote/engine.rs`
- Modify：`src/conversion/remote/mod.rs`、`src/conversion/mod.rs`（匯出 `GoogleEngine` 供 crate 內使用）

**Interfaces：**
- Consumes：`merge`、`chunks`、`request_for`、`chars_of`
- Produces：

```rust
// mod.rs
#[derive(Debug, Clone)]
pub struct RemoteReply { pub request: RemoteRequest, pub text: Option<String> }
/// 每個 request 都必須得到剛好一個 reply；放棄的請求以 text: None 回覆
pub trait RemoteConverter: Debug {
    fn request(&self, req: RemoteRequest);
    fn try_recv(&self) -> Option<RemoteReply>;
}

// store.rs：內部可變，供引擎與編輯器以 Rc 共用
pub(crate) struct RemoteStore;
impl RemoteStore {
    pub(crate) fn new() -> RemoteStore;
    pub(crate) fn set_converter(&self, conv: Option<Box<dyn RemoteConverter>>); // 同時清空查詢中清單
    pub(crate) fn set_flags(&self, suspended: bool, prefer_user: bool);
    pub(crate) fn lookup(&self, req: &RemoteRequest) -> Option<String>;
    pub(crate) fn request(&self, req: RemoteRequest);
    pub(crate) fn seed(&self, req: RemoteRequest, text: String);
    pub(crate) fn pump(&self) -> bool;    // 收取回應；收件匣有文字時為真
    pub(crate) fn absorb(&self) -> bool;  // 收件匣移入快取；有移入時為真
    pub(crate) fn generation(&self) -> u64;
    pub(crate) fn invalidate(&self);      // 詞庫變動時使暫存的轉換結果失效
}

// engine.rs
pub(crate) struct GoogleEngine;
impl GoogleEngine { pub(crate) fn new(local: ChewingEngine, store: Rc<RemoteStore>) -> GoogleEngine; }
impl ConversionEngine for GoogleEngine {}
```

規則：

- 快取最多 256 筆，滿了移除最久未更新者。`lookup` 依序找：完全相同 → 拼音相同但前文不同（最近更新者）→ 最長的拼音前綴（前文相同者優先，再取最近更新者）。前文不同時仍沿用，是為了避免左側用字更新時右側跳回本機結果。
- 完全相同的那筆若字數與音節數不同，記為「不採用」：`lookup` 直接回傳 `None`，也不再重送。
- `text: None` 只移出查詢中清單，不進收件匣、不進快取，之後可以重送。
- `request`：已有完全相同的快取、查詢中、暫停中或沒有 converter 時不送。
- 暫停時 `lookup` 一律回傳 `None`，並清空快取與收件匣。
- `GoogleEngine::convert` 記住上一次的結果，以組字內容（符號、gap、選取）與 `generation()` 判斷是否可直接沿用。

- [ ] **Step 1：寫會失敗的測試**（以 `testing::FakeConverter` 記錄請求並手動給回應）

```rust
#[test] fn exact_then_other_context_then_prefix() {}
#[test] fn rejected_length_is_not_requested_again() {}
#[test] fn none_reply_allows_retry_and_is_not_pending() {}
#[test] fn duplicate_request_is_sent_once() {}
#[test] fn out_of_order_replies_land_on_their_own_request() {}
#[test] fn suspended_store_forgets_and_sends_nothing() {}
#[test] fn evicts_oldest_after_256() {}
#[test] fn without_converter_equals_fuzzy_engine() { /* Vec<Outcome> 完全相同 */ }
#[test] fn convert_is_memoized_until_generation_changes() { /* 以計數的 lookup 或本機引擎呼叫次數驗證 */ }
```

- [ ] **Step 2：執行** `cargo test -p chewing remote`，預期編譯失敗。
- [ ] **Step 3：實作。**
- [ ] **Step 4：執行同一指令**，預期全過。
- [ ] **Step 5：Commit** `feat(remote): add cache and google engine`

---

### Task 7：接上編輯器

**Files：**
- Modify：`src/editor/mod.rs`、`src/editor/google_tests.rs`

**Interfaces：**
- Consumes：`RemoteStore`、`GoogleEngine`、`FakeConverter`
- Produces：

```rust
pub fn set_remote_converter(&mut self, conv: Option<Box<dyn RemoteConverter>>);
/// 有可套用的結果。不改變顯示內容
pub fn remote_pending(&self) -> bool;
/// 套用結果，回傳顯示內容是否有變。只能在前端確定可以更新畫面時呼叫
pub fn apply_remote(&mut self) -> bool;
// EditorOptions 新增
pub remote_prefer_user_phrases: bool, // 預設 true
pub remote_suspended: bool,           // 預設 false
```

規則（都只在 `GoogleEngine` 生效）：

- `SharedState` 持有 `Rc<RemoteStore>`，切換引擎不會遺失 converter。選項變更時呼叫 `set_flags`。
- `process_keyevent`、`Editor::select`、`apply_remote` 結束時，對尚未查詢的各段送出請求。正在選字、快速選字或 `nth_conversion != 0` 時不送。
- `remote_pending`：組字區為空、正在選字、快速選字或 `nth_conversion != 0` 時為假，否則為 `pump()`。組字區為空時，在下一次 `process_keyevent` 結束時直接把收件匣收進快取。
- `commit()`：取目前顯示的那筆 `Outcome` 送出，不呼叫 `snapshot_corrections`，不呼叫 `auto_learn`，最後把 `nth_conversion` 歸零。
- 按過 Tab 後繼續編輯時（既有呼叫 `snapshot_corrections` 的地方），改為把當時顯示的所有音節詞以 `Manual` 選取固定，再把 `nth_conversion` 歸零。
- 不執行 `snapshot()`（`auto_snapshot_selections`）。
- `learn_phrase`、`unlearn_phrase` 之後呼叫 `invalidate()`。

- [ ] **Step 1：寫會失敗的測試**

```rust
#[test] fn shows_local_first_then_remote() {
    // 回應前 display 為本機結果且 remote_pending 為假；給回應後 pending 為真但 display 不變；
    // apply_remote 回傳真後 display 為遠端結果
}
#[test] fn typing_ahead_keeps_applied_prefix() { /* 套用 2 音節結果後再打 1 音節，前 2 字不變 */ }
#[test] fn commit_never_applies_unseen_reply() { /* 收件匣有結果但未套用，Enter 送出的是畫面上的本機結果 */ }
#[test] fn tab_then_commit_outputs_displayed_text() { /* 套用遠端 → Tab 到本機結果 → Enter，送出等於按 Enter 前的 display */ }
#[test] fn tab_then_typing_freezes_displayed_text() { /* 之後遠端回應也不改變已固定的字 */ }
#[test] fn reply_is_withheld_while_selecting() { /* 按下方向鍵進入選字後 pending 為假，Esc 離開後為真 */ }
#[test] fn insert_in_middle_keeps_alignment() { /* 套用後左移游標插入一音節，其餘字不變；舊請求的回應到達後也不錯位 */ }
#[test] fn history_is_untouched() { /* 送出前後 UserHistory::to_writer 的輸出位元組相同 */ }
#[test] fn suspended_sends_no_request() {}
#[test] fn converter_survives_engine_switch() { /* Google → Chewing → Google 後仍會送出請求 */ }
#[test] fn late_reply_after_commit_is_harmless() { /* pending 為假，下一句不受影響 */ }
#[test] fn other_engines_never_request() {}
```

- [ ] **Step 2：執行** `cargo test -p chewing google_tests`，預期編譯失敗。
- [ ] **Step 3：實作。**
- [ ] **Step 4：執行** `cargo test -p chewing -p chewing_capi -p chewing-cli`，預期全過。
- [ ] **Step 5：Commit** `feat(editor): apply remote conversion asynchronously`

---

### Task 8：選字與自動送出後其他字不變

**Files：**
- Modify：`src/editor/mod.rs`、`src/editor/google_tests.rs`

**Interfaces：**
- Consumes：`RemoteStore::seed`、`chunks`、`request_for`、`chars_of`
- Produces：`SharedState::reseed(&mut self, chars: Vec<String>)`：`chars` 為各符號應顯示的字。先以選取內容更新對應位置，再由左到右對每一段 `seed`。

使用時機：

- 按鍵或 `Editor::select` 前後，符號相同但選取範圍有變時，以變更前顯示的字呼叫。
- `try_auto_commit` 移除前段後，以剩下的字呼叫。

- [ ] **Step 1：寫會失敗的測試**

```rust
#[test] fn selecting_a_word_keeps_both_sides() {
    // 套用遠端整句後，選取中間一字：左右的字都不變，且沒有送出新請求
}
#[test] fn quick_select_keeps_both_sides() { /* cycle_first_n_selects = 3、space_is_select_key = true */ }
#[test] fn select_api_keeps_both_sides() { /* 透過 Editor::select(n) */ }
#[test] fn auto_commit_keeps_remaining_text() { /* auto_commit_threshold = 4，輸入第 5 個音節：送出的字加上剩餘顯示等於原本顯示 */ }
#[test] fn typing_after_selection_requests_only_the_tail() {}
```

- [ ] **Step 2：執行** `cargo test -p chewing google_tests`，預期新測試失敗（左右的字跳回本機結果）。
- [ ] **Step 3：實作。**
- [ ] **Step 4：執行** `cargo test -p chewing`，預期全過。
- [ ] **Step 5：Commit** `feat(editor): keep surrounding text stable after selection`

---

### Task 9：加詞時補上聲調

**Files：**
- Modify：`src/editor/mod.rs`（`learn_phrase_in_range_quiet`）、`src/editor/google_tests.rs`

**Interfaces：**
- Produces：`SharedState::resolve_tones(&self, syllables: &[Syllable], phrase: &str) -> Vec<Syllable>`。只處理沒有聲調的音節：檢查一聲（無聲調）、ˊ、ˇ、ˋ、˙ 五種讀音，以 `LookupStrategy::Standard` 查該字，剛好一種符合才替換，否則保留原音節。只在 Google 引擎使用，並用替換後的音節檢查「已有」與儲存。

- [ ] **Step 1：寫會失敗的測試**

```rust
#[test] fn added_phrase_gets_unique_tones() { /* 無聲調輸入「小明」後 Ctrl+2：user_dict 的鍵為 ㄒㄧㄠˇ ㄇㄧㄥˊ */ }
#[test] fn ambiguous_tone_is_kept_as_typed() { /* 「王」同時有 ㄨㄤˊ、ㄨㄤˋ → 保留 ㄨㄤ */ }
#[test] fn typed_tone_is_never_changed() {}
#[test] fn added_phrase_takes_effect_immediately() { /* 加詞後再次輸入同音，遠端回傳不同字時顯示自訂詞 */ }
#[test] fn fuzzy_engine_add_phrase_is_unchanged() {}
```

- [ ] **Step 2：執行**，預期失敗。**Step 3：實作。** **Step 4：執行** `cargo test -p chewing`，預期全過。
- [ ] **Step 5：Commit** `feat(editor): resolve tones when adding phrases`

---

### Task 10：非同步用戶端與斷路器

**Files：**
- Create：`chewing-cloud/src/breaker.rs`、`chewing-cloud/src/client.rs`
- Modify：`chewing-cloud/src/lib.rs`

**Interfaces：**
- Consumes：`Fetcher`、`FetchError`、`RemoteConverter`、`TestServer`
- Produces：

```rust
pub(crate) struct Breaker;
impl Breaker {
    pub(crate) fn new() -> Breaker;
    pub(crate) fn allow(&self, now: Instant) -> bool;
    pub(crate) fn success(&mut self);
    pub(crate) fn failure(&mut self, now: Instant, hard: bool); // Blocked 與 Protocol 為 hard
}
#[derive(Debug)]
pub struct GoogleClient;
impl GoogleClient {
    /// notify 會在工作執行緒呼叫，只能轉發訊息
    pub fn new(config: GoogleClientConfig, notify: impl Fn() + Send + Sync + 'static) -> GoogleClient;
}
impl RemoteConverter for GoogleClient {}
```

規則：

- 一條工作執行緒。建立後先以固定內容 `ni'hao` 預熱連線，結果丟棄。
- 排隊中的請求，若新請求的前文相同且拼音以它為開頭，就捨棄舊的並回覆 `None`。正在進行的請求不取消。
- 連線錯誤時立即重試一次，重試成功不算失敗；逾時不重試。
- 連續 3 次失敗後暫停 30 秒，之後每次失敗加倍，上限 10 分鐘。hard 失敗直接暫停。暫停期間請求立即回覆 `None`。成功後全部歸零。
- `Drop`：設定停止旗標後立即返回，不等待網路。旗標與 `notify` 的呼叫共用同一把鎖，確保 `Drop` 返回後不會再呼叫 `notify`。

- [ ] **Step 1：寫會失敗的測試**

```rust
#[test] fn breaker_opens_after_three_soft_failures() { /* 第 3 次後 allow(t+29s) 為假、allow(t+31s) 為真 */ }
#[test] fn breaker_doubles_up_to_ten_minutes() {}
#[test] fn breaker_opens_immediately_on_hard_failure() {}
#[test] fn breaker_resets_on_success() {}
#[test] fn replies_and_notifies() {}
#[test] fn burst_sends_only_latest() { /* 伺服器延遲回應第一筆，期間送 5 筆遞增請求：伺服器只收到第一筆與最後一筆，5 筆都有回覆 */ }
#[test] fn stale_connection_is_retried_once() { /* 伺服器先 CloseBeforeReply 再正常回應 → 得到文字，斷路器未計失敗 */ }
#[test] fn drop_returns_quickly_and_silences_notify() { /* 伺服器 Hang 時 drop 在 100 ms 內返回，之後不再呼叫 notify */ }
#[test] fn logs_contain_no_input() { /* 以測試用 logger 收集記錄，不得出現拼音、前文或結果 */ }
```

- [ ] **Step 2：執行** `cargo test -p chewing-cloud`，預期編譯失敗。
- [ ] **Step 3：實作。** 佇列使用 `Mutex<VecDeque<_>>` 與 `Condvar`。
- [ ] **Step 4：連續執行 10 次** `cargo test -p chewing-cloud`，預期每次都全過。
- [ ] **Step 5：Commit** `feat(cloud): add asynchronous client with circuit breaker`

---

### Task 11：實際流程驗證與文件

**Files：**
- Modify：`chewing-cloud/examples/ime_eval.rs`（`--live`、`--latency`）、`NEWS`、`README.md`

- [ ] **Step 1：加入 `--live`**：以 `GoogleClient` 接上 `Editor`，逐鍵輸入，收到通知就 `apply_remote`，每句最多等 2 秒，最後以兩次 Enter 送出並比對送出的文字。
- [ ] **Step 2：執行** `--live`，預期整句正確數與任務 5 的同步結果相差不超過 2 句，且每句送出的文字等於送出前的 `display()`。超過時找出原因。
- [ ] **Step 3：加入 `--latency`**：對整份題庫的無聲調按鍵，量測每次 `process_keyevent` 加一次 `display()` 的時間，輸出中位數與第 95 百分位數，比較 `FuzzyChewingEngine`、`GoogleEngine` 連線中，以及端點指向 `http://127.0.0.1:9`（斷網）三種情況。
- [ ] **Step 4：執行** `--latency`（release）。門檻：兩種 Google 情況的中位數都不得比 `FuzzyChewingEngine` 多 5 ms 以上。未達標時先用剖析工具找熱點再修改。
- [ ] **Step 5：更新文件。** `NEWS` 的 0.14.0 New API 與 Changes 各加一條。`README.md` 說明 `chewing-cloud` 是選用元件、會把輸入內容傳給 Google、預設不啟用。把兩份新輸出補進 `ime_eval-result.md`。
- [ ] **Step 6：完整驗證**
  - `rustfmt --edition 2024 --check` 只檢查本計畫新增的檔案：無差異。master 的 `cargo fmt --all -- --check` 本來就有差異（如 `src/conversion/chewing.rs:557`），不要重新格式化既有檔案
  - `cargo test --workspace`：全過
  - `cargo tree -p chewing -e normal`：與 master 相同，沒有新增套件
  - 在 `windows-chewing-tsf` 執行 `cargo check -p chewing_tip --target x86_64-pc-windows-msvc` 與 `--target i686-pc-windows-msvc`（都加 `--locked`）：成功，且該 repo 的原始碼沒有改動
- [ ] **Step 7：Commit** `docs: describe google engine and evaluation results`

## 完成條件

- 任務 5、11 的門檻全部達標，結果記錄在 `chewing-cloud/testdata/ime_eval-result.md`。
- 未設定 converter 或斷網時可以正常打字，內容不會遺失。
- Windows 輸入法仍可編譯，現有使用者行為不變。背景程式、選單與安裝檔屬於第二階段。

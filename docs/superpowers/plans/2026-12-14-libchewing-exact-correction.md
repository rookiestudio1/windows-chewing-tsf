# libchewing Exact 更正比對 實作計畫

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal：** 更正紀錄只在「左鄰詞與右鄰詞都對上」時才給 `EXACT_BONUS`，讓單字更正不再無故切斷詞組（例：句首「一下」被轉成「一 | 夏」）。

**Architecture：** `CorrectionMarks` 改存 `(left, right)` 成對資料；decoder 的 `cost_fun` 拿掉 exact 加分，改在 `find_k_paths` 內依路徑（前一個詞、下一個詞，結尾用 `<EOS>`）計算；`rank()` 保留只比對左鄰的寬鬆加分。

**Tech Stack：** Rust（libchewing master `cb582fe2`），`cargo test`。

**Spec：** `docs/superpowers/specs/2026-12-14-libchewing-exact-correction-design.md`

## Global Constraints

- 程式庫位置：`E:\Works\rust_project\libchewing`，在新分支 `fix/exact-correction-context` 上開發。
- 不改歷史檔格式，不改 `EXACT_BONUS`（10.0）與 `GLOBAL_BONUS`（5.0）的數值。
- exact 加分固定為 `EXACT_BONUS`，不再使用 `max(cost)`；`rank()` 的左鄰加分維持 `EXACT_BONUS.max(cost)`。
- 程式碼註解使用繁體中文，縮排沿用 libchewing 既有的 rustfmt 設定（4 空白，以專案設定為準）。
- 未經使用者同意不 commit、不 push。

## Review Focus

1. 路徑的第一個詞（前一個詞是 `<BOS>`）：紀錄 `(<BOS>, w, r)` 必須能在句首對上，由 Task 2 的 `exact_context_at_buffer_start_still_applies` 測試涵蓋。
2. 整句只有一個詞：紀錄 `(<BOS>, w, <EOS>)` 只在單獨輸入時生效，由 Task 2 的 `bos_eos_correction_only_for_whole_buffer` 測試涵蓋。
3. `Gap::Break`／使用者手動選字造成 lattice 缺邊：本次修改不碰 lattice 建構，沿用既有的 `chewing.rs` 測試把關。
4. 選字清單排序不退步：`rank()` 仍讓左鄰對上的字排前面，由 Task 2 的 `rank_keeps_left_context_preference` 測試涵蓋。
5. 舊歷史檔讀入後的 marks 正確：由 Task 1 改寫 `history.rs` 既有 round-trip 測試的斷言涵蓋。

---

### Task 1：`CorrectionMarks` 改為成對資料

**Files：**
- Modify：`src/user/corrections.rs`（`CorrectionMarks`、`NodeCorrection`、`index_insert`、`index_remove`、測試）
- Modify：`src/user/history.rs`（測試中的 `.lefts`/`.rights` 斷言）
- Modify：`src/conversion/decoder.rs`（暫時把 `correction_bonus` 改用新 API，維持舊語意，讓程式能編譯）

**Interfaces：**
- Produces：
  - `pub struct CorrectionMarks { pub contexts: BTreeSet<(WordId, WordId)>, pub global: bool }`
  - `impl CorrectionMarks { pub fn matches(&self, left: WordId, right: WordId) -> bool; pub fn has_left(&self, left: WordId) -> bool; pub fn has_right(&self, right: WordId) -> bool; pub fn is_empty(&self) -> bool }`

- [ ] **Step 1：寫失敗測試**（`corrections.rs` tests）
  - `marks_keep_context_pairs`：observe `(甲, 乙)` 與 `(丙, 丁)` 給同一個 word 後，`matches(甲, 乙)` 與 `matches(丙, 丁)` 為 true，`matches(甲, 丁)`、`matches(丙, 乙)` 為 false；`has_left(甲)`、`has_right(丁)` 為 true。
  - `flapping_replaces_the_slot` 改用 `contexts` 斷言：同 slot 改選另一個詞後，舊詞的 marks 不再含該 pair。
- [ ] **Step 2：** `cargo test --lib user::corrections` → 編譯失敗（沒有 `matches` 等方法）。
- [ ] **Step 3：實作。** `NodeCorrection` 改存 `contexts`；`index_remove` 在沒有其他相同 `(wid, syllables, left, right)` 紀錄時移除該 pair，該詞全部紀錄都沒了就移除節點。`decoder.rs` 的 `correction_bonus` 先改成 `w2.corr.has_left(w1.wid) || w1.corr.has_right(w2.wid)`，行為不變。`history.rs` 測試中原本沒有 `assert!` 的 `.lefts`/`.rights` 運算式，改成 `assert!(... .contexts.contains(&(BOS, EOS)))` 這類實際斷言。
- [ ] **Step 4：** `cargo test --lib` → 全部 PASS。
- [ ] **Step 5：** 記錄變更（不 commit，等使用者同意）。

### Task 2：decoder 依路徑計算 exact 加分

**Files：**
- Modify：`src/conversion/decoder.rs`（`cost_fun`、`rank`、`find_k_paths`、新增 `exact_bonus`）
- Test：`src/conversion/chewing.rs` tests、`src/conversion/decoder.rs` tests

**Interfaces：**
- Consumes：Task 1 的 `CorrectionMarks::{matches, has_left}`
- Produces：`fn exact_bonus(prev_prev: WordId, prev: &Candidate, next: WordId) -> f64`（模組私有；對上就回傳 `EXACT_BONUS`，否則 0.0）

- [ ] **Step 1：寫失敗測試**（`chewing.rs`：另建 `correction_dictionary(st)`，收錄 一(ㄧ)、依(ㄧ，pref -50)、一下(ㄧ ㄒㄧㄚˋ)、下／夏(ㄒㄧㄚˋ)、載(ㄗㄞˇ)、看(ㄎㄢˋ)，由測試自行呼叫 `UserHistory::observe_correction` 寫入紀錄；比對 `outcomes[0]` 各 interval 的 text）
  - `bos_correction_does_not_split_phrase`：`(<BOS>, 一, 載)` 存在時，`ㄧ ㄒㄧㄚˋ` → `["一下"]`。
  - `left_context_correction_does_not_split_phrase`：`(看, 一, 載)` 存在時，`ㄎㄢˋ ㄧ ㄒㄧㄚˋ` → `["看", "一下"]`。
  - `exact_context_at_buffer_start_still_applies`：`(<BOS>, 一, 下)` 存在時，`ㄧ ㄒㄧㄚˋ` → `["一", "下"]`。
  - `exact_context_in_middle_still_applies`：`(看, 一, 下)` 存在時，`ㄎㄢˋ ㄧ ㄒㄧㄚˋ` → `["看", "一", "下"]`。
  - `bos_eos_correction_only_for_whole_buffer`：`(<BOS>, 依, <EOS>)` 存在時，`ㄧ` → `["依"]`，`ㄧ ㄒㄧㄚˋ` → `["一下"]`。
  - `rank_keeps_left_context_preference`（`decoder.rs`）：`依` 帶 `(看, 依, 載)` 的 marks、`一` 沒有時，以 prev=看 呼叫 `rank` → 依 排第一。
- [ ] **Step 2：** `cargo test --lib conversion` → `bos_correction_does_not_split_phrase`、`left_context_correction_does_not_split_phrase`、`bos_eos_correction_only_for_whole_buffer` FAIL；其餘 PASS（用來確認測試確實在測新語意）。
- [ ] **Step 3：實作。**
  - `cost_fun` 移除 exact 加分，保留 global 加分（`GLOBAL_BONUS.max(cost)`）。
  - `rank` 在 `cost_fun` 之外，對 `cand.corr.has_left(prev.wid)` 扣 `EXACT_BONUS.max(cost)`。
  - `find_k_paths` 在內層 `for ent in &entries` 中：`ent.tid == 0` 時不加分；否則 `pp = trails[trails[ent.tid].0].1.cand.wid`，扣 `exact_bonus(pp, &prev, e.cand.wid)`。
  - 結尾收集 finals 時，對每個 entry 以 `next = WordId::EOS` 同樣扣分，再排序。
  - 在 `find_k_paths` 文件註解說明：加分依賴前一個詞，在「(位置, 最後一個詞)」狀態下是近似解。
- [ ] **Step 4：** `cargo test` 全專案 → 全部 PASS；`cargo clippy --all-targets` 無新警告。
- [ ] **Step 5：** 記錄變更（不 commit）。

### Task 3：用真實資料驗證

**Files：**
- Modify：`<暫存目錄>\repro`（依賴改指向 `E:/Works/rust_project/libchewing`，並配合 master API 調整）

- [ ] **Step 1：** 跑重現工具（載入你真實的歷史）→ `ㄧ ㄒㄧㄚˋ`、`ㄧˊ ㄒㄧㄚˋ` 第一名都是「一下」；`ㄉㄥˇ ㄧ ㄒㄧㄚˋ`、`ㄎㄢˋ ㄧ ㄒㄧㄚˋ` 結果不變。
- [ ] **Step 2：** 回報結果，詢問是否 commit，以及要不要接著把 TSF 改成用本機 libchewing 編譯。

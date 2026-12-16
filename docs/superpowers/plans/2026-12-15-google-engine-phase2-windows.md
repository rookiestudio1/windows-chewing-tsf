# Google 選字引擎第二階段（Windows）Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** 讓 Windows 上的新酷音輸入法可以使用第一階段完成的 Google 選字引擎，並在設定程式中開關。

**Architecture:** `chewing_tip.dll` 不連網，以專屬執行緒經具名管道向常駐的 `chewing_tip_host.exe` 查詢，後者用 `chewing-cloud` 連到 Google。回應到達時以 `PostMessage` 回到 TSF 執行緒，在編輯工作階段內套用並改寫組字區。設定程式負責開關與同意說明。

**Tech Stack:** Rust 2024、`windows` 0.62、`interprocess` 2.4、libchewing（本機路徑相依）、Tauri 2＋React（設定程式）、WiX 7。

**Spec:** `docs/superpowers/specs/2026-12-15-google-conversion-engine-design.md`（第 6、8 節與「驗證」）

## Global Constraints

- 工作目錄：`E:\Works\rust_project\google-phase2\` 下放三個並排的資料夾，`..\libchewing` 這類相對路徑才會正確：
  - `libchewing`：從 `E:\Works\rust_project\libchewing` 開 worktree，分支 `feat/google-windows`
  - `windows-chewing-tsf`：從 `E:\Works\rust_project\windows-chewing-tsf` 開 worktree，分支 `feat/google-windows`
  - `windows-chewing-preferences`：從上游 clone，分支 `feat/google-windows`
- 只在本機 commit，不 push。日後推送只推 `rookie`，絕不推上游，也不開 PR。新的 clone 要先設定 `remote.pushDefault=rookie`，並把 `origin` 的推送網址設為 `disabled://do-not-push-to-upstream`。
- 這台電腦滿載時曾重開機並弄壞檔案：`CARGO_BUILD_JOBS=4`，同時執行的行程最多 3 個，每次大量編譯前先 commit，突變測試在副本上做。
- 程式碼註解使用繁體中文與台灣用詞。Rust 用 rustfmt 預設，PowerShell 與 TypeScript 縮排 2 格。只對新增的檔案跑 rustfmt。
- 上游目前沒用到的程式（`ChewingIpcClient`、`OnTestKeyDown` 等）不刪除也不重排，減少日後合併衝突。
- 單元測試不得連網，也不得使用正式的管道名稱。只有標明「手動」的步驟可以連到 Google，且只送固定的範例文字。
- `cargo tree -p chewing_tip --target x86_64-pc-windows-msvc` 不可出現 `chewing-cloud`。
- 任何記錄都不可包含拼音、前文、按鍵或結果。背景程式的記錄器必須套用 `chewing_cloud::is_log_safe`。
- `conv_engine` 預設維持 1。未使用 Google 引擎時，DLL 不建立執行緒、視窗，也不連管道。
- 所有 TSF 進入點：要求編輯工作階段時不可持有 `TextService::inner` 的借用。唯一例外是 `DoEditSession` 完全不碰 `inner` 的同步唯讀工作階段（既有的 `SelectionRect` 與 Task 7 的 `InputScopes`）；回呼內用 `try_borrow_mut`，不可 `unwrap`。恐慌會讓使用者的 App 當掉。
- 安裝 MSI 會取代使用者正在使用的輸入法，而且需要系統管理員權限，一律由使用者確認後執行。

## 即時候選模式完成後的調整（2026-12-16）

`docs/superpowers/plans/2026-12-16-instant-candidates.md` 先完成，執行本計畫時以下內容以現有程式為準：

- `render_preedit` 已在 `tip/src/text_service/preedit.rs`，Task 8 沿用，不必再抽出。`set_composition_string` 改為接收 `CompositionString`，並多了 `first_attribute` 與 `anchor` 兩個欄位，`merge_pending` 要一併取用 `fresh` 的值。
- 引擎對應在 `preedit::engine_kind`，Task 7 的 `remote::configure` 沿用。`conv_engine = 3` 時不論是否開啟即時候選都要回傳 `GoogleEngine`。
- 即時候選模式套用遠端結果後，除了組字區，也要更新候選視窗。`Editor::apply_remote()` 已經以候選是否改變作為回傳值。
- 中英混打：第一個候選含英文時，`accepts_remote` 為假，整段都不送遠端，也不套用結果。接上 Google 時要改成只送中文段。還沒認出是英文之前的字母會以注音送出，需要評估是否延遲送出。
- 即時候選自動送出最前面的詞（`send_overflow`）時，還沒有像 `try_auto_commit` 一樣保留遠端的顯示結果，接上 Google 時要補。
- 設定程式的原始碼建置與 `-PreferencesDir` 已完成，Task 10 沿用。設定程式把即時候選列為「模式」選單的一項（`src/instant.ts` 的 `MODES`、`modeOf`、`withMode`），設定檔仍分成 `instant_candidates` 與 `conv_engine`。Task 9 加入 Google 選詞時，要決定「即時候選＋Google」如何在同一個選單中選擇。

## Review Focus

1. 在密碼欄輸入時切換視窗再回來（`on_thread_focus` 會重建 `Editor`）：不可因為重建而恢復查詢。→ Task 7 `rebuilt_editor_stays_suspended`
2. 背景程式卡住時切換輸入法或關閉 App：必須立即結束，不可卡住。→ Task 5 `drop_returns_while_call_is_stuck`
3. 打字途中背景程式當掉或被更新：照常用本機結果，恢復後能再次使用，不會有某一段永遠停在本機結果。→ Task 5 `dropped_pipe_answers_none_and_recovers`
4. 背景程式由某個 App 啟動後，那個 App 開過的檔案要能刪除、連線要能關閉。→ Task 3 `launched_process_inherits_no_handles`
5. 回應在送出文字或離開欄位之後才到：不可再出現一份文字，也不可改到別的欄位。→ Task 5 `old_converter_gets_no_late_replies`，Task 8 手動項目

## 檔案配置

| 檔案 | 責任 |
|---|---|
| `libchewing/chewing-cloud/src/blocking.rs`（新） | 可多執行緒共用的同步查詢器，含斷路器與重試 |
| `crates/chewing_tip_core/src/ipc/channel.rs`（新） | 可取消、有時限的管道用戶端 |
| `crates/chewing_tip_core/src/ipc/remote.rs`（新） | `IpcSession`／`IpcConverter`：佇列、重試、通知 |
| `crates/chewing_tip_core/src/host.rs`（新） | 背景程式的可信位置、能否啟動、啟動方式 |
| `crates/chewing_tip_core/src/ipc/{messages,varlink,named_pipe}.rs` | 新方法 `Convert`、不洩漏內容的 `Debug`、可指定路徑的 listener |
| `crates/chewing_tip_host/`（新） | `main.rs` 進入點、`logging.rs` 記錄過濾、`server.rs` 管道伺服器、`lifecycle.rs` 啟動條件與結束 |
| `tip/src/text_service/remote.rs`（新） | 選項對應、輸入範圍判斷、通知視窗、套用結果的編輯工作階段 |
| `tip/src/text_service/{mod,chewing,edit_session}.rs` | 接線 |
| `windows-chewing-preferences/src/google.ts`（新） | 是否需要同意與說明文字 |

---

### Task 1: 工作環境與 AppContainer 可行性驗證

設計文件要求先確認沙箱 App 能否使用。這個任務產出結論與探測程式，不寫正式功能。

**Files:**
- Create: `windows-chewing-tsf/crates/chewing_tip_core/examples/appcontainer_probe.rs`
- Modify: `windows-chewing-tsf/crates/chewing_tip_core/Cargo.toml`（`windows` 功能 `Win32_Security_Isolation`、`Win32_System_IO`，視需要增加）

**Interfaces:**
- Produces: ledger 中的裁決「沙箱 App：A／B／C」，Task 3 與 Task 6 依此實作。

- [ ] **Step 1: 建立三個工作資料夾**（依 Global Constraints），確認基準：`cargo test --locked -p chewing_tip -p chewing_tip_core` 為 9＋8 通過，`libchewing` 的 `cargo test --workspace` 全過，設定程式 `npm ci && npm run build` 成功。
- [ ] **Step 2: 寫探測程式**，三種模式：
  - `server`：以 `create_pipe_listener` 監聽，收到什麼就回傳什麼。加 `--grant` 時，另外對自己的行程物件加入「所有應用程式套件」的 `PROCESS_QUERY_LIMITED_INFORMATION` 權限（只加這一項）。
  - `client`：逐項印出成功或錯誤碼：取得管道名稱、連線並來回一次、`OpenProcess`、`QueryFullProcessImageNameW`、讀取 `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion` 的 64 位元檢視、讀取 `%USERPROFILE%\Chewing\tsf_config.toml`。
  - `spawn-client`：用 `CreateAppContainerProfile`（名稱 `chewing.probe`）與 `PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES` 在 AppContainer 內啟動 `client`，結束後 `DeleteAppContainerProfile`。
- [ ] **Step 3: 執行。** 以 `-Ctarget-feature=+crt-static` 編譯並複製到暫存資料夾，用 `icacls <暫存資料夾> /grant *S-1-15-2-1:(OI)(CI)RX` 讓沙箱能讀取。x86_64 與 i686 各跑一次，`server` 分別不加與加上 `--grant`。管道名稱是正式名稱，執行前確認沒有其他背景程式。
  Expected：非沙箱的 `client` 全部成功。沙箱的結果依下表裁決。
- [ ] **Step 4: 依結果寫入裁決**（不放寬身分檢查）：

| 結果 | 裁決 |
|---|---|
| 不加 `--grant` 就能查到路徑 | A：不需額外處理 |
| 加了 `--grant` 才能查到 | B：背景程式啟動時對自己加上這項權限 |
| 都不行，或連不上管道 | C：沙箱 App 使用本機結果，列入已知限制 |

- [ ] **Step 5: 確認 `chewing` 只有一份。** 以暫時的相依驗證過（2026-12-15），Task 6 加入 crate 後再以 `cargo tree -d` 確認。
- [ ] **Step 6: Commit** `test(ipc): add AppContainer probe`，訊息內文寫明結果。

---

### Task 2: libchewing — 可共用的同步查詢器

背景程式要服務多個連線。若每個連線各建一個 `GoogleClient`，斷路器會各自計算，也會重複預熱；共用一個則 `retain` 會互相取消。因此把「斷路器＋重試」抽成同步版本，`GoogleClient` 改為使用它。

**Files:**
- Create: `libchewing/chewing-cloud/src/blocking.rs`
- Modify: `libchewing/chewing-cloud/src/{lib,client,breaker}.rs`

**Interfaces:**
- Produces（`chewing_cloud::BlockingClient`，`Send + Sync`）：
  - `pub fn new(config: &GoogleClientConfig) -> BlockingClient`
  - `pub fn warm_up(&self)`
  - `pub fn convert(&self, request: &RemoteRequest) -> Option<String>`：有文字、空字串（查無可用結果）、`None`（失敗或暫停中）

- [ ] **Step 1: 寫失敗的測試**（沿用 `TestServer`）：
  - `usable_unusable_and_failed_are_distinct`：依序回應正常、字數不符、HTTP 500，得到 `Some("你好")`、`Some("")`、`None`。
  - `requests_run_concurrently`：兩筆各延遲 1 秒的查詢由兩條執行緒送出，總時間小於 1.8 秒。
  - `breaker_is_shared_between_threads`：執行緒甲收到 429 後，執行緒乙立即得到 `None`，伺服器收到的請求數不增加。
  - `pause_log_names_the_reason`：429 觸發暫停時，記錄含 `Blocked(429)`，且不含請求的拼音與前文。
- [ ] **Step 2: 執行** `cargo test -p chewing-cloud blocking`，Expected：編譯失敗，找不到 `BlockingClient`。
- [ ] **Step 3: 實作。** 斷路器放在 `Mutex`，查詢期間不可持有鎖。把 `client.rs` 的 `fetch()` 搬進來，`Breaker` 的失敗方法增加原因參數（一併解決第一階段延後的 M3）。`GoogleClient::run` 改用 `BlockingClient`。
- [ ] **Step 4: 執行** `cargo test --workspace`，Expected：全過，`GoogleClient` 既有測試不修改。
- [ ] **Step 5: Commit** `feat(cloud): add blocking client shared by threads`

---

### Task 3: 設定欄位、可信位置與啟動背景程式

**Files:**
- Create: `crates/chewing_tip_core/src/host.rs`
- Modify: `crates/chewing_tip_core/src/{lib,config,shell,sandbox}.rs`、`crates/chewing_tip_core/Cargo.toml`

**Interfaces:**
- Produces:
  - `ChewingTsfConfig::google_prefer_user_phrases: bool`（預設 `true`）、`pub const CONV_ENGINE_GOOGLE: i32 = 3`、`ChewingTsfConfig::uses_google(&self) -> bool`
  - `host::trusted_host_path() -> Result<PathBuf, ShellError>`
  - `host::is_trusted_host(pid: u32) -> bool`：debug 版一律接受，但記錄一次警告
  - `host::is_trusted_image(path: &Path) -> bool`：上一項的比對部分，不受 debug 影響，不分大小寫
  - `host::can_launch_host() -> bool`
  - `host::launch_host() -> Result<(), ShellError>`，內部使用 `fn launch_detached(exe: &Path, args: &[&str]) -> Result<u32, ShellError>`（回傳 pid）
  - `fn host_environment(vars: impl Iterator<Item = (OsString, OsString)>) -> Vec<(OsString, OsString)>`
  - `fn may_launch(app_container: bool, msix: bool, integrity_rid: u32) -> bool`

- [ ] **Step 1: 寫失敗的測試：**
  - `google_settings_survive_round_trip`：`conv_engine = 3`、`google_prefer_user_phrases = false` 寫成 TOML 再讀回不變。
  - `missing_google_setting_defaults_to_true`：空白 TOML 讀出為 `true`，`conv_engine` 為 1。
  - `trusted_path_is_in_64bit_program_files`：等於 `%ProgramW6432%\ChewingTextService\chewing_tip_host.exe`。x86_64 與 i686 都要跑。
  - `other_locations_are_not_trusted`：`C:\Program Files (x86)\…`、使用者資料夾、同目錄的其他檔名為假；大小寫不同為真。
  - `environment_keeps_only_whitelist`：只保留 `SystemRoot`、`SystemDrive`、`USERPROFILE`、`TEMP`、`TMP`、`ProgramW6432`、`CHEWING_USER_PATH`（否則自訂資料夾的使用者會讀到不同的設定檔），以及 `HTTP_PROXY`、`HTTPS_PROXY`、`ALL_PROXY`、`NO_PROXY`，不分大小寫；`CHEWING_PATH` 等會被去除。
  - `only_medium_integrity_desktop_apps_launch`：`may_launch(false, false, 0x2000)` 為真；沙箱、MSIX、低（0x1000）、高（0x3000）、系統（0x4000）為假。
  - `launched_process_inherits_no_handles`：建立可繼承的匿名管道，用 `launch_detached` 啟動 `ping.exe -n 4 127.0.0.1`，關閉本行程的寫入端後，讀取端必須在 1 秒內得到 EOF。
- [ ] **Step 2: 執行** `cargo test -p chewing_tip_core`，Expected：編譯失敗。先以 `std::process::Command` 實作 `launch_detached`，確認 `launched_process_inherits_no_handles` 會失敗，再改成正式做法。
- [ ] **Step 3: 實作。**
  - 目錄由 `LOCAL_MACHINE` 以 `KEY_WOW64_64KEY` 讀取 `SOFTWARE\Microsoft\Windows\CurrentVersion` 的 `ProgramFilesDir`。不使用環境變數。
  - 啟動用 `CreateProcessW`，`bInheritHandles = false`，旗標 `CREATE_BREAKAWAY_FROM_JOB | CREATE_NEW_PROCESS_GROUP | CREATE_DEFAULT_ERROR_MODE | CREATE_UNICODE_ENVIRONMENT`，工作目錄設為執行檔所在目錄。因 job 限制而得到 `ERROR_ACCESS_DENIED` 時，去掉 `CREATE_BREAKAWAY_FROM_JOB` 再試一次。不等待子行程，並關閉取得的控制代碼。
  - `shell::launch_tip_host` 改為呼叫 `host::launch_host`（舊做法會清空環境變數，啟動後無法連網）。
- [ ] **Step 4: 執行** `cargo test -p chewing_tip_core` 與 `cargo test -p chewing_tip_core --target i686-pc-windows-msvc`，Expected：全過。
- [ ] **Step 5: Commit** `feat(core): add google settings and safe host launcher`

---

### Task 4: 通訊格式與可取消的管道

**Files:**
- Create: `crates/chewing_tip_core/src/ipc/channel.rs`
- Modify: `crates/chewing_tip_core/src/ipc.rs`、`ipc/{messages,varlink,named_pipe}.rs`

**Interfaces:**
- Produces:
  - `messages::Convert { pub pinyin: Vec<String>, pub context: String }`，`Convert::METHOD = "im.chewing.cloud.Convert"`，與 `RemoteRequest` 互轉，`fn validate(&self) -> bool`
  - `messages::ConvertReply { pub text: String }`，`messages::{ERROR_UNAVAILABLE = "im.chewing.cloud.Unavailable", ERROR_INVALID = "im.chewing.cloud.InvalidRequest"}`
  - `named_pipe::create_pipe_listener_at(path: &str)`，`create_pipe_listener()` 改為呼叫它
  - `named_pipe::MAX_MESSAGE: usize = 64 * 1024`
  - `channel::StopEvent`（`Clone + Send + Sync`）：`new() -> io::Result<Self>`、`set(&self)`、`wait(&self, Duration) -> bool`
  - `channel::PipeChannel`：`connect(path: &str, verify: &dyn Fn(u32) -> bool) -> Result<Self, ChannelError>`、`call(&mut self, call: &MethodCall, timeout: Duration, stop: &StopEvent) -> Result<MethodReply, ChannelError>`
  - `channel::ChannelError { NotFound, Untrusted, Stopped, Timeout, Broken }`

- [ ] **Step 1: 寫失敗的測試**（管道名稱用 `\\.\pipe\chewing.test.<uuid>`）：
  - `validate_limits`：64 個音節、64 字前文可以；65 個、65 字、空的拼音陣列、`""`、`"NI"`、`"ni'hao"`、7 個字母、含控制字元的前文都不行。
  - `debug_output_hides_content`：`Convert`、`MethodCall`、`MethodReply` 的 `{:?}` 不含拼音、前文與文字，但保留方法名稱。
  - `call_round_trip`：兩次呼叫依序得到各自的回應，其中一筆超過 4 KiB。
  - `call_stops_immediately`：伺服器不回應時，另一執行緒呼叫 `set()`，500 ms 內得到 `Stopped`。
  - `call_times_out`：時限 100 ms，得到 `Timeout`，且同一個 `PipeChannel` 之後一律回傳 `Broken`，避免讀到遲來的回應。
  - `closed_pipe_is_broken`、`missing_pipe_is_not_found`、`rejected_server_receives_nothing`（`verify` 回傳假時得到 `Untrusted`，伺服器讀到 0 位元組）。
  - `oversized_reply_is_broken`：伺服器送出超過 `MAX_MESSAGE` 且沒有結尾的資料。
- [ ] **Step 2: 執行** `cargo test -p chewing_tip_core ipc`，Expected：編譯失敗。
- [ ] **Step 3: 實作。** `CreateFileW` 使用 `FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION`（不讓伺服器冒用使用者身分）。忙線時 `WaitNamedPipeW` 最多 100 ms。讀寫以 `WaitForMultipleObjects` 同時等待 I/O 與停止事件。停止或逾時時先 `CancelIoEx`，再以 `GetOverlappedResult(…, true)` 等它真正結束，才能釋放緩衝區。
- [ ] **Step 4: 執行** x86_64 與 i686 的 `cargo test -p chewing_tip_core`，Expected：全過。連跑 5 次都通過。
- [ ] **Step 5: Commit** `feat(ipc): add convert method and cancellable channel`

---

### Task 5: IpcSession 與 IpcConverter

**Files:**
- Create: `crates/chewing_tip_core/src/ipc/remote.rs`

**Interfaces:**
- Consumes: Task 3 的 `is_trusted_host`、`can_launch_host`、`launch_host`；Task 4 全部。
- Produces:
  - `pub struct IpcOptions { pub pipe_path: String, pub verify: Box<dyn Fn(u32) -> bool + Send>, pub launch: Box<dyn Fn() -> bool + Send>, pub call_timeout: Duration, pub connect_wait: Duration, pub retry_after: Duration }`，`IpcOptions::production() -> Result<IpcOptions, IpcError>`：2.5 秒、2 秒、30 秒，`launch` 為「`can_launch_host()` 且啟動成功」
  - `IpcSession::start(options: IpcOptions, notify: impl Fn() + Send + 'static) -> io::Result<IpcSession>`。`Drop` 會停止並等待執行緒結束，之後保證不再呼叫 `notify`
  - `IpcSession::converter(&self) -> IpcConverter`：取得新的傳輸層，先前取得的不再收到回應
  - `IpcConverter: RemoteConverter`

行為：

- 有第一個請求時才連線。找不到管道就呼叫 `launch`，成功後每 50 ms 試一次，最多 `connect_wait`。
- 同時只有一筆在管道中。`retain` 直接放棄佇列中過時的請求並回 `None`。
- 背景程式回覆 `error` 時該筆為 `None`，連線保留。其他失敗都中斷連線，把目前與佇列中的請求全部回 `None`，`retry_after` 內的新請求也立即回 `None`，不連線也不啟動。
- 只在收到有文字的結果時通知，與 `GoogleClient` 相同。

- [ ] **Step 1: 寫失敗的測試**（同行程內的假伺服器，`retry_after` 縮短為 300 ms）。「每個請求剛好一個回應」是共同斷言，以輔助函式檢查送出數與回應數相等，再等 100 ms 確認沒有多餘的：
  - `text_is_delivered_and_notified`、`empty_text_is_delivered_without_notification`、`error_reply_is_none_and_keeps_connection`
  - `obsolete_requests_are_not_sent`：第一筆未回應時依序 `retain`＋`request` 四次，伺服器只收到第一筆與最後一筆。
  - `missing_host_is_launched_once`：`launch` 內建立假伺服器，得到文字，呼叫次數為 1。
  - `failed_launch_answers_none_at_once`：`launch` 回傳假，連送三筆都在 100 ms 內得到 `None`，`launch` 只呼叫 1 次；`retry_after` 過後再送會再試一次。
  - `dropped_pipe_answers_none_and_recovers`：伺服器收到請求後中斷，得到 `None`；重新建立伺服器並經過 `retry_after` 後得到文字。
  - `untrusted_host_receives_nothing`、`timeout_answers_none`
  - `old_converter_gets_no_late_replies`：取得新的 `converter()` 後，舊請求的回應不會出現在任何一個，也不通知。
  - `drop_returns_while_call_is_stuck`：伺服器不回應，`call_timeout` 為 10 秒，`drop` 在 500 ms 內返回，之後 `notify` 不再被呼叫。等待啟動期間 `drop` 也一樣。
- [ ] **Step 2: 執行** `cargo test -p chewing_tip_core remote`，Expected：編譯失敗。
- [ ] **Step 3: 實作。** 佇列以 `Mutex`＋`Condvar`；`Drop` 的順序為標記停止、喚醒、`StopEvent::set`、`join`。`notify` 只由工作執行緒呼叫，所以 `join` 之後不會再發生。
- [ ] **Step 4: 執行** x86_64 與 i686 各 5 次，Expected：全過。
- [ ] **Step 5: Commit** `feat(ipc): add remote converter over named pipe`

---

### Task 6: 背景程式 chewing_tip_host

**Files:**
- Create: `crates/chewing_tip_host/{Cargo.toml,build.rs,app.manifest}`、`crates/chewing_tip_host/src/{main,server,lifecycle,logging}.rs`、`crates/chewing_tip_core/examples/cloud_probe.rs`
- Modify: `Cargo.toml`（workspace 成員；`chewing-cloud = { path = "../libchewing/chewing-cloud" }`）

**Interfaces:**
- Consumes: `BlockingClient`、`is_log_safe`、`Convert`、`Stop`、`create_pipe_listener_at`、`ChewingTsfConfig::uses_google`
- Produces:
  - `server::serve(listener, convert: Arc<dyn Fn(&RemoteRequest) -> Option<String> + Send + Sync>, on_stop: Arc<dyn Fn() + Send + Sync>)`
  - `logging::build(output: impl Append) -> impl log::Log`（`src/logging.rs`）：正式執行與測試共用，內含 `is_log_safe` 過濾
  - `lifecycle::is_enabled() -> bool`（讀不到設定檔時為假）、`lifecycle::stop_running_host() -> bool`
  - 命令列：無參數為正常執行；`--stop` 結束執行中的背景程式；`-a` 將 debug 記錄輸出到呼叫它的主控台。其他參數忽略（安裝檔登錄的網址會帶參數）

`build.rs` 與 `app.manifest` 取自 `f25729d^:crates/chewing_tip_host/`，`uiAccess` 維持 `false`。不加入任何 UI 相依。

- [ ] **Step 1: 寫失敗的測試**（`server.rs`，測試用管道名稱，`convert` 為假函式）：
  - `answers_text_empty_and_failure`：分別得到 `text`、空的 `text`、`ERROR_UNAVAILABLE`。
  - `invalid_requests_are_rejected_without_converting`：65 個音節得到 `ERROR_INVALID`，`convert` 未被呼叫，同一連線之後仍可使用。
  - `slow_client_does_not_block_others`：甲的轉換延遲 1 秒，乙在 300 ms 內得到回應。
  - `oversized_message_closes_connection`、`malformed_json_closes_connection`、`unknown_method_is_an_error`：不影響其他連線。
  - `stop_method_triggers_callback`
  - `logs_contain_no_input`：以 trace 等級收集上述所有情境的記錄，不含拼音、前文與文字。
  - `second_listener_fails`：同一管道名稱不能有第二個執行個體。
  - `logger_drops_http_records`：對 `main.rs` 實際使用的記錄器送入 target 為 `ureq::run`、`ureq_proto::util` 的各等級記錄，全部不輸出；`chewing_cloud` 的記錄會輸出。（`logs_contain_no_input` 的 `convert` 是假的，測不到這點。）
- [ ] **Step 2: 執行** `cargo test -p chewing_tip_host`，Expected：編譯失敗。
- [ ] **Step 3: 實作。** 未啟用時在建立管道前就結束。啟用時建立管道（失敗代表已有一個，安靜結束）、預熱、服務，另以一條執行緒每 5 秒檢查設定，關閉後結束行程。每個連線的執行緒堆疊 256 KiB。`--stop` 送出 `Stop` 後等待該 pid 結束，最多 3 秒；仍在執行且路徑可信時才以 `TerminateProcess` 結束。Task 1 的裁決為 B 時，啟動時對自己的行程物件加上該權限。
- [ ] **Step 4: 執行** `cargo test -p chewing_tip_host`，Expected：全過。`cargo tree -p chewing_tip_host --prefix none` 中 `chewing v` 只有一種來源，`cargo tree -p chewing_tip` 沒有 `chewing-cloud`。
- [ ] **Step 5: 手動確認真實連線。** `cloud_probe` 以 `IpcOptions::production()`（`verify` 改為一律接受）送出固定的 `ni hao` 並印出結果與耗時。用 debug 版背景程式與 `CHEWING_USER_PATH` 指到暫存資料夾的設定檔（`conv_engine = 3`）執行。Expected：`你好`，第二次小於 150 ms。把設定改回 1，背景程式在 10 秒內結束。
- [ ] **Step 6: Commit** `feat: add cloud conversion host process`

---

### Task 7: DLL 接線——引擎、重建與隱私

**Files:**
- Create: `tip/src/text_service/remote.rs`
- Modify: `tip/src/text_service/{mod,chewing,edit_session}.rs`、`tip/Cargo.toml`

**Interfaces:**
- Consumes: `IpcSession`、`IpcOptions::production`、`ChewingTsfConfig::{uses_google, google_prefer_user_phrases}`
- Produces:
  - `remote::configure(opt: &mut EditorOptions, cfg: &ChewingTsfConfig, suspended: bool)`：設定 `conversion_engine`、`remote_prefer_user_phrases`、`remote_suspended`
  - `remote::is_private(scopes: &[InputScope]) -> bool`
  - `edit_session::InputScopes`（同步唯讀工作階段，`scopes(&self) -> Vec<InputScope>`）
  - `ChewingTextService` 新欄位 `remote: Option<IpcSession>`、`private_input: bool`、`secure_mode: bool`

- [ ] **Step 1: 寫失敗的測試**（`remote.rs`）：
  - `engine_mapping`：0、1、2、3 對應 `SimpleEngine`、`ChewingEngine`、`FuzzyChewingEngine`、`GoogleEngine`，其他值為 `ChewingEngine`。
  - `rebuilt_editor_stays_suspended`：同一設定以 `suspended = true` 套用到全新的 `EditorOptions` 後，`remote_suspended` 為真。
  - `private_scopes`：`IS_PASSWORD`、`IS_NUMERIC_PASSWORD`、`IS_NUMERIC_PIN`、`IS_ALPHANUMERIC_PIN`、`IS_PRIVATE` 為真，混在其他範圍中也為真；空清單、`IS_DEFAULT`、`IS_URL` 為假。
- [ ] **Step 2: 執行** `cargo test -p chewing_tip remote`，Expected：編譯失敗。
- [ ] **Step 3: 實作。**
  - `build_editor_from_cfg` 增加 `suspended` 參數並呼叫 `configure`。
  - `apply_runtime_config`：`uses_google()` 且非安全模式時，沒有 `IpcSession` 就建立，然後對新的 `Editor` 呼叫 `set_remote_converter(Some(Box::new(session.converter())))`。不使用時捨棄 `IpcSession`。建立失敗只記錄，以本機結果繼續。
  - `ActivateEx` 的 `_dwflags` 含 `TF_TMAE_SECUREMODE` 時設定 `secure_mode`，完全不建立 `IpcSession`。`Activate` 視為一般模式。
  - `on_keydown` 在把按鍵交給編輯器之前，若使用 Google 引擎且編輯器為空、未在組字，就以 `TF_ES_SYNC | TF_ES_READ` 讀取 `GUID_PROP_INPUTSCOPE`（`ITfContext::GetAppProperty` → 以目前選取範圍呼叫 `ITfReadOnlyProperty::GetValue(ec, range)` 取得 VARIANT → 轉成 `ITfInputScope` → `GetInputScopes`，陣列以 `CoTaskMemFree` 釋放），更新 `private_input` 與 `remote_suspended`。讀不到視為一般欄位。以 debug 記錄讀到的範圍**編號**與是否暫停，讀取失敗時記錄在哪一步失敗；不記錄任何文字。
  - `deactivate` 一開始就捨棄 `IpcSession`，再處理其他資源。
- [ ] **Step 4: 執行** `cargo test -p chewing_tip`，並對 x86_64、i686 執行 `cargo check --locked`。Expected：全過。`cargo tree -p chewing_tip` 沒有 `chewing-cloud`。
- [ ] **Step 5: Commit** `feat(tip): wire up google engine and privacy suspension`

---

### Task 8: DLL 接線——收到結果後更新畫面

這個任務多為 TSF 介面，無法自動測試，以程式規則與 Task 11 的手動清單驗證。能抽出的部分仍先寫測試。

**Files:**
- Modify: `tip/src/text_service/{remote,mod,chewing,edit_session}.rs`

**Interfaces:**
- Produces:
  - `chewing::render_preedit(editor: &Editor) -> CompositionString`（從 `update_preedit` 抽出，`commit` 為空）
  - `edit_session::write_composition(context, ec, composition: &ITfComposition, da_atom, text: &CompositionString) -> Result<()>`（從 `SetCompositionString::DoEditSession` 抽出，行為不變）
  - `remote::merge_pending(pending: &mut CompositionString, fresh: CompositionString)`：保留原本的 `commit`，其餘取 `fresh`
  - `remote::NotifyWindow`：`new(service: ComObject<TextService>) -> Result<NotifyWindow>`、`target(&self) -> NotifyTarget`（`Send`，`post(&self)`）
  - `remote::ApplyRemote`（`ITfEditSession`）
  - `TextService::apply_remote_later(&self)`、`TextService::apply_remote_now(&self, ec: u32, context: &ITfContext)`

規則（寫在 `remote.rs` 開頭的註解）：

1. 通知視窗為 message-only（`HWND_MESSAGE`），在 `Activate` 的執行緒建立。管道執行緒只呼叫 `PostMessageW`。
2. 收到通知時以 `try_borrow_mut` 取得服務；失敗就設定 `remote_deferred`，由既有的 `tail_handler` 補做。
3. 條件全部成立才要求工作階段：有焦點、組字中、`remote_pending()` 為真。`ITfContext` 取自組字區本身（`ITfComposition::GetRange` → `ITfRange::GetContext`），不用目前焦點。
4. **釋放借用之後**才以 `TF_ES_ASYNC | TF_ES_READWRITE` 要求工作階段。被拒絕時什麼都不改。
5. `DoEditSession` 內重新以 `try_borrow_mut` 取得服務並再次檢查第 3 點，且組字區必須是要求時的同一個。成立才呼叫 `apply_remote()`，有改變時把 `render_preedit` 的結果寫入。
6. 若先前按鍵的工作階段還沒執行（`pending_edit` 仍有內容），不直接寫入，改以 `merge_pending` 更新那一筆，否則稍後會被舊內容蓋掉。
7. 簡體輸出要經過與按鍵相同的轉換。
8. 在 `TextService_Impl::OnKeyDown` 的 `tail_handler` 旁（不是 `on_keydown` 內，那裡有多個提早返回），若 `remote_pending()` 為真就對自己送一次通知，處理選字期間或先前被拒絕而保留的結果。
9. `Deactivate` 的順序：捨棄 `IpcSession`（等待執行緒結束）→ 銷毀通知視窗 → 其餘既有步驟。

- [ ] **Step 1: 寫失敗的測試**：`merge_pending_keeps_commit`（原有 `commit` 為「你好」、舊 `preedit`，合併後 `commit` 不變，`preedit`、`segments`、`cursor` 為新值）；`render_preedit` 以記憶體詞庫的 `Editor` 驗證注音在開頭、中間、結尾三種位置的文字與區段。
- [ ] **Step 2: 執行** `cargo test -p chewing_tip`，Expected：編譯失敗。
- [ ] **Step 3: 抽出 `render_preedit` 與 `write_composition`**，行為不變，測試通過後先 commit `refactor(tip): extract preedit rendering`。
- [ ] **Step 4: 實作其餘部分。** 視窗程序沿用 `FpGuard::enter()`，與現有兩個視窗相同。
- [ ] **Step 5: 執行** `cargo test --locked -p chewing_tip -p chewing_tip_core -p chewing_tip_host` 與兩個 target 的 `cargo check --locked`，Expected：全過。逐條對照規則 1～9，並以 `rg "borrow_mut\(\)|unwrap\(\)" tip/src/text_service/remote.rs` 確認沒有違反。
- [ ] **Step 6: Commit** `feat(tip): update preedit when google results arrive`

---

### Task 9: 設定程式

**Files**（`windows-chewing-preferences`）：
- Create: `src/google.ts`、`tests/google.test.ts`
- Modify: `src/App.tsx`、`src/config.tsx`、`src-tauri/src/config.rs`、`src-tauri/Cargo.toml`、`src-tauri/Cargo.lock`、`package.json`

**Interfaces:**
- Consumes: `chewing_tip_core::{config::ChewingTsfConfig, host::launch_host}`
- Produces:
  - `export const GOOGLE_ENGINE = 3`
  - `export function needsConsent(current: number | undefined, next: number): boolean`
  - `export const CONSENT_MESSAGE: string`

說明文字（照抄）：

```
使用 Google 選詞時，您正在輸入的讀音，以及同一句中已經顯示的文字，會透過網路傳送給 Google，由 Google 決定用字。

不會傳送：英文、數字、符號、App 名稱、文件內容與您的詞庫。密碼欄位會自動停用。

無法連線時會自動改用本機選詞。這項服務不是 Google 正式提供的功能，日後可能失效。

要使用 Google 選詞嗎？
```

- [ ] **Step 1: 依 modern-web-guidance 技能查詢表單與停用狀態的做法，再開始修改介面。**
- [ ] **Step 2: 寫失敗的測試** `tests/google.test.ts`（`node --test`，放在 `src` 外，不影響 `tsc`）：`needsConsent(1, 3)`、`needsConsent(undefined, 3)` 為真；`needsConsent(3, 3)`、`needsConsent(3, 1)`、`needsConsent(1, 2)` 為假。`package.json` 加入 `"test": "node --test \"tests/*.test.ts\""`。執行 `npm test`，Expected：找不到模組。
- [ ] **Step 3: 實作 `google.ts`**，`npm test` 通過。
- [ ] **Step 4: 修改相依**：`chewing_tip_core = { path = "../../windows-chewing-tsf/crates/chewing_tip_core" }`，`[patch."crates-io"] chewing = { path = "../../libchewing" }`。`cargo build` 確認成功。
- [ ] **Step 5: 修改介面**：
  - 「模式」加入 `<Option value="3">Google 選詞（需要網路）</Option>`，`conv_engine_to_value(3)` 為「Google 選詞」。
  - 選取時若 `needsConsent` 為真，以 `ask(CONSENT_MESSAGE, { title: "Google 選詞", kind: "warning", okLabel: "使用", cancelLabel: "取消" })` 詢問，不同意就維持原設定。
  - 匯入設定檔也要檢查；不同意時匯入其餘設定，模式維持目前的值。
  - 「模式」下方加勾選項「自訂詞優先於 Google」（`google_prefer_user_phrases`），模式不是 3 時停用。說明：「自訂詞與常用詞同音時，常用詞也會被取代，不打聲調時較容易發生。」
- [ ] **Step 6: 儲存後啟動背景程式**：`save_config` 成功且 `uses_google()` 時呼叫 `launch_host()`，失敗只記錄，不讓儲存失敗。
- [ ] **Step 7: 驗證**：`npm test`、`npm run build`、`cargo test`。以 `CHEWING_USER_PATH` 指到暫存資料夾執行程式並截圖：取消同意時模式不變、同意後存檔為 3、未選 Google 時勾選項停用、其他設定值不變。
- [ ] **Step 8: Commit** `feat: add google conversion engine option`

---

### Task 10: 安裝檔與說明文件

**Files:**
- Modify: `installer/windows-chewing-tsf.wxs`、`build-installer-x64.ps1`、`xtask/src/installer.rs`、`README.md`、`CHANGELOG.md`

- [ ] **Step 1: wxs**
  - 加入 `chewing_tip_host.exe`，獨立元件。
  - 同元件加入登入啟動：`HKLM\Software\Microsoft\Windows\CurrentVersion\Run`，名稱 `ChewingTipHost`，值 `"[INSTALLFOLDER64]chewing_tip_host.exe"`（含引號）。
  - 以 `<Binary>` 內嵌同一個執行檔，`StopTipHost` 為立即執行的自訂動作，參數 `--stop`，`Return="ignore"`，排在 `InstallValidate` 之前，安裝、升級、修復與解除安裝都執行。內嵌是因為升級時舊版可能沒有這個檔案，新版則尚未安裝。
- [ ] **Step 2: 建置腳本**
  - 以**另一次** cargo 呼叫編譯 x86_64 的 `chewing_tip_host` 並複製，不可併入現有那次。併在一起時 cargo 會統一 `ureq` 的功能，把背景程式的 TLS 套件也編進 DLL，而且 `cargo tree` 看不出來。在腳本與 `xtask` 的該處寫明原因。不編譯 i686 版。
  - 新增參數 `-PreferencesDir`，預設 `..\windows-chewing-preferences`。資料夾存在時執行 `npm ci`、`npm run tauri build -- --no-bundle`，使用產生的 `ChewingPreferences.exe`；不存在時沿用 `-ComponentsDir` 的版本並顯示警告「這個版本的設定程式可能不支援 Google 選詞」。
  - `xtask` 的 `build-installer` 同樣加入 `chewing_tip_host.exe`。
- [ ] **Step 3: 文件**：README 的隱私政策補上選用的 Google 選詞（預設關閉、傳送哪些內容、密碼欄停用、如何關閉）。CHANGELOG 的 Unreleased 加入功能說明與「nix 建置尚未包含背景程式」。
- [ ] **Step 4: Commit 後建置 MSI**：`./build-installer-x64.ps1 -ComponentsDir E:\Works\rust_project\windows-chewing-tsf\build\installer -UpdateVersion`。Expected：產生 MSI，版本高於目前安裝的 26.12.764，DLL 後綴也不同。
- [ ] **Step 5: 不安裝的檢查**：以 `msiexec /a <msi> /qn TARGETDIR=<暫存資料夾>` 解開，確認有 `chewing_tip_host.exe`、新的 `ChewingPreferences.exe`、兩種 DLL；以 `wix msi decompile` 確認登入啟動值與 `StopTipHost` 的順序。解開的背景程式在設定為 1 時立即結束，結束碼 0。
- [ ] **Step 6: Commit** `build: ship cloud host in installer`（含版本檔）

---

### Task 11: 整體驗證（需要使用者）

- [ ] **Step 1: 自動檢查**：三個 repo 的完整測試；`chewing_tip` 的 x86_64 與 i686 release 建置；`cargo tree -p chewing_tip` 沒有 `chewing-cloud`。
- [ ] **Step 2: 最終審查**（依執行方式）並完成修正後，重新建置 MSI。
- [ ] **Step 3: 請使用者確認後安裝。** 先告知：會取代目前的輸入法、需要系統管理員權限、可能要重新登入；退回方式是重新安裝 `dist\windows-chewing-tsf-26.12.764-x64.msi`，並把模式改回「智慧選詞」。備份 `%USERPROFILE%\Chewing`。
- [ ] **Step 4: 手動清單**（使用者操作，逐項記錄結果）：

| 項目 | 預期 |
|---|---|
| 升級後未更改設定 | 行為與先前相同，沒有 `chewing_tip_host.exe` |
| 設定程式選 Google 選詞並同意 | 背景程式啟動，存檔後不會被改回 |
| 記事本、Chrome、Word 不打聲調輸入「今天天氣很好」 | 先出現本機結果，隨即更新 |
| 開始功能表搜尋或其他 UWP App、一個 32 位元 App | 依 Task 1 的裁決 |
| 選過字之後繼續打 | 選過的字不變 |
| 選字視窗開啟時、按過 Tab 時 | 內容不會自行變動 |
| 快速打字後立即按兩次 Enter | 送出的字與畫面相同，沒有重複文字 |
| 打到一半切換視窗、切換輸入法、關閉 App | 沒有停頓，沒有多餘文字 |
| 關閉網路後打字，再恢復 | 打字不停頓，恢復後重新使用 Google |
| 工作管理員結束背景程式 | 照常打字，約 30 秒後恢復 |
| 私密欄位（做法見下方） | 一般欄位有查詢，私密欄位沒有 |
| 設定改回智慧選詞 | 10 秒內背景程式結束 |
| 登出再登入 | 使用 Google 選詞時自動啟動，未使用時不存在 |

  私密欄位的驗證：一般密碼欄大多會直接關閉輸入法，沒有查詢不代表功能正常，所以要有對照。
  1. 先執行 `chewing_tip_host.exe --stop`，再執行 `chewing_tip_host.exe -a`（已有一個在執行時，後者會安靜結束，看不到記錄）。
  2. 以偵錯器或 DebugView 類工具看 DLL 記錄的範圍編號。
  3. 對照組：一般文字欄輸入兩個音節以上，確認背景程式記錄到查詢。
  4. 測試組：必須是**能打出中文組字**，且 DLL 記錄到私密範圍編號的欄位。先試 Edge InPrivate 與 Chrome 無痕視窗的文字欄是否回報 `IS_PRIVATE`；沒有的話，寫一個小視窗程式以 `SetInputScope(hwnd, IS_PRIVATE)` 產生這種欄位。確認組字時沒有新增查詢，切換視窗再回來也一樣。
  5. 找不到符合條件的欄位就如實回報「未驗證」，不可當成通過。

- [ ] **Step 5:** 有問題時以 superpowers:systematic-debugging 找出原因，先寫能重現的測試再修正（TSF 介面部分除外，記錄重現步驟）。
- [ ] **Step 6:** 依 superpowers:finishing-a-development-branch 收尾。三個 repo 的合併與推送由使用者決定，只能推到 `rookie`。

## 已知限制

- 沒有文字輸入範圍資訊的 App，密碼欄會被視為一般欄位；多數這類欄位本來就會關閉輸入法。
- 背景程式中斷後約 30 秒內使用本機結果。
- 系統管理員權限執行的 App 不會啟動背景程式，但已在執行時可以使用。
- nix 建置檔未更新。ARM64 安裝檔的背景程式為 x64 版，未經測試。

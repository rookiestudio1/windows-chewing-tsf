# Google 選字引擎：在 libchewing 加入雲端轉換，供 Windows／Linux／macOS 共用

狀態：使用者已於 2026-12-15 核准。第一階段已完成；同日依使用者決定「設定程式一併納入」修訂第 6 節，
並依第一階段的結果更新第 1 節的介面（修訂處待使用者隨第二階段計畫一起確認）

## 目的

使用者覺得 Google 注音的自動選字最準，想在 Windows App、macOS 與 Linux 都能用到，
而且要像 Android 的注音鍵盤一樣**可以不打聲調**。

調查時用 60 句自造的日常句子實測（本機引擎用空白的使用者詞庫）：

| 輸入方式 | 本機 libchewing | Google 拼音代碼 |
|---|---|---|
| 有打聲調 | 57 句全對（`ChewingEngine`） | 59（依聲調驗證結果） |
| 不打聲調，連續輸入 | 45（`FuzzyChewingEngine`） | 55（沿用現有切音節）／56（改良切音節） |
| 不打聲調，音節都切對 | 49 | 59 |

- Google 的注音代碼 `zh-hant-t-i0-und` 有聲調時只對 54 句，而且完全不接受沒有聲調的輸入，
  所以**一律使用拼音代碼 `zh-hant-t-i0-pinyin`**。
- 「連續輸入」的落差來自切音節：例如「是我」ㄕ＋ㄨㄛ 會黏成「說」。
- 樣本小且為自造，只足以決定方向，不能當成品質保證。

## 目標／非目標／反目標

目標：

- 照常打注音，聲調可打可不打，由 Google 決定整句用字。
- 同一份核心供 Windows（windows-chewing-tsf）、Linux 與 macOS（fcitx5-chewing）使用。
- 沒有網路、逾時或端點失效時，自動使用本機結果，打字不中斷。

非目標：

- 不移植或操控 Chrome 擴充功能，也不重現 Android 的引擎。
- 選字視窗的候選字仍由本機詞庫提供，不向 Google 要單一詞的候選清單。
- 最後一個還沒打完的音節維持顯示注音，不做即時預測。
- 不自動猜測有歧義的切法（見設計 1）。60 句中有 3 句會遇到，由使用者按空白鍵或聲調鍵分開。
- 許氏、倚天 26 鍵、大千 26 鍵與拼音鍵盤不支援省略聲調，但打了聲調仍可使用 Google 選字。
- 第一版不支援 ibus，也不做原生 InputMethodKit 前端。
- 不以併回上游為前提（上游隱私政策寫明不對外傳送資料）。

反目標（發生就算失敗）：

- 按鍵因為等網路而卡住。
- 手動選過的字被 Google 改掉，或送出的字與畫面上看到的不同。
- 使用者沒開啟時就有資料送出，或密碼欄的內容被送出。

## 限制與已知事實

端點（未公開、無保證，隨時可能失效）：

- `GET https://inputtools.google.com/request`，參數 `text`、`itc=zh-hant-t-i0-pinyin`、`num`、
  `cp=0`、`cs=1`、`ie=utf-8`、`oe=utf-8`。不需要金鑰或登入。
- 音節以 `'` 分隔。不分隔會誤判，例如提案 `tian` 變成「天」。
- 前文格式為 `|前文,拼音`，前文先做一次百分號編碼，再隨整個參數編碼一次。
  前文「他買了一」可讓 `liang'che` 的首選成為「輛車」。
- 回應為 `["SUCCESS",[[輸入,[候選…],[],{annotation,matched_length,…}]]]`。
  首選涵蓋整段輸入，後面的候選多半只涵蓋開頭。
- 沿用連線約 20～75 ms，首次連線約 150～300 ms。
- 28 音節以內正常，30 音節以上曾出現字數與音節數不符。
- 可接受不完整音節，例如 `jin't't'q` 得到「今天天氣」。
- 採中國讀音：`le'se` 可得「垃圾」、`han` 可得「和」，但 `xi'dai` 得不到「攜帶」。

現有程式：

- 引擎介面是 `ConversionEngine::convert(&self, ctx, &Composition) -> Vec<Outcome>`，
  為同步呼叫，每次按鍵會呼叫好幾次，在 Windows 上跑在 App 的 UI 執行緒。
- `ConversionEngineKind::FuzzyChewingEngine` 已支援省略聲調，TSF 設定為 `conv_engine = 2`。
- TSF 的 DLL 載入在每個 App 裡，其中 AppContainer 類的 App 可能不能連網。
- `chewing_tip_core::ipc` 的具名管道用戶端還在，但目前沒有人使用。背景程式
  `chewing_tip_host.exe` 曾因 **UI 視窗層級權限**問題被撤掉（`ff26229`、`f25729d`、`53a59db`），
  與 IPC 本身無關。這次的背景程式沒有 UI。
- release 版的 `connect_and_attest` 要求背景程式有受信任的簽章，自行編譯的版本會被拒絕。
- 設定程式 `ChewingPreferences.exe` 的原始碼在獨立的 repo
  `codeberg.org/chewing/windows-chewing-preferences`，存檔時只保留自己認得的設定。
- 清空環境變數啟動的程式無法連網（Winsock 需要 `SystemRoot`），舊的 `launch_tip_host` 就是這樣啟動。

## 做法（已選 A）

- **A. 在 libchewing 加入 Google 拼音引擎，先顯示本機結果再更新（採用）**：
  三個平台共用，斷線時有備援。代價是需要非同步更新，Windows 要多一個背景程式。
- B. 只改進本機模糊引擎：可離線、無隱私問題，但不打聲調時目前明顯較差。
- C. 每個平台各寫一套新輸入法：工作量最大，準確度不會更好。

## 設計

### 整體結構

```
libchewing workspace
  chewing（核心，不含網路）      GoogleEngine、RemoteConverter trait、音節→拼音、驗證與合併
  chewing-cloud（新 crate）      GoogleClient：HTTPS、逾時、斷路器、工作執行緒
  chewing_capi                   feature "google"：把 GoogleClient 接進來並匯出 C API
        │                                    │
 Windows：chewing_tip.dll               Linux／macOS：fcitx5-chewing
  IpcConverter ─具名管道→ chewing_tip_host.exe（內含 GoogleClient）
```

核心 crate 不增加網路相依套件。Windows 的 DLL 也不連結 `chewing-cloud`。

### 1. 非同步模型（核心）

`convert()` 只讀快取，不等網路：

1. `process_keyevent` 結束時，引擎針對目前的 `Composition` 算出需要的分段，
   快取沒有、也沒有正在查詢的才送出請求。
2. 工作執行緒收到回應後放進收件匣，並呼叫前端註冊的通知函式。
3. 前端回到自己的執行緒後分兩步處理，確保編輯器不會領先畫面：
   - `Editor::remote_pending() -> bool`：有可套用的結果時回傳真，不改變任何狀態。
   - `Editor::apply_remote() -> bool`：把收件匣移進快取，回傳顯示內容是否有變。
     只能在前端確定可以更新畫面時呼叫。
4. 若正在選字（`Selecting`／`QuickSelect`）或 `nth_conversion != 0`（按過 Tab），
   `remote_pending()` 回傳假，收件匣先保留，離開該狀態後再套用。這樣選單或 Tab 循環到一半時，內容不會變動。

送出（commit）時的規則是**畫面上是什麼就送出什麼**，不為了等 Google 而延後，
也不在送出的瞬間套用收件匣裡尚未顯示的結果。

核心與傳輸層的介面：

```rust
pub struct RemoteRequest { pub pinyin: Vec<String>, pub context: String }
pub struct RemoteReply { pub request: RemoteRequest, pub text: Option<String> }

pub trait RemoteConverter: Debug {
    /// 排入請求，不可阻塞
    fn request(&self, req: RemoteRequest);
    /// 告知仍然需要的請求，其餘排隊中的請求應放棄並以 None 回應
    fn retain(&self, wanted: &[RemoteRequest]) {}
    /// 取出一筆已完成的回應
    fn try_recv(&self) -> Option<RemoteReply>;
}
```

每個請求都必須得到剛好一個回應。`text` 有三種狀態：有文字；空字串代表查無可用結果，
不需要再查；`None` 代表失敗或放棄，之後可以重送。遠端沒有可用結果時，沿用已有的最長前綴，
不整段退回本機，避免畫面在沒有通知的情況下改變。

通知函式由建立 `RemoteConverter` 的一方在建構時傳入，型別為 `Fn() + Send + Sync`，
可能在任何執行緒被呼叫，裡面只能轉發訊息，不可直接碰 `Editor`。

新增 `ConversionEngineKind::GoogleEngine`：

- 詞庫查詢沿用模糊模式（`FuzzyPartialPrefix`）。所有比對 `FuzzyChewingEngine` 的地方都要一併檢查。
- 以 `Editor::set_remote_converter(Option<Box<dyn RemoteConverter>>)` 注入傳輸層。
  沒有注入時只有本機結果。

切音節：

- 一鍵對應一個符號的鍵盤（標準、倚天 41 鍵、精業、IBM）使用 `fuzzy_key_press`，可省略聲調。
  其他鍵盤使用 `key_press`，因為同一鍵代表多個符號時，現有的切法會提早切斷。
- 改良：下一個符號接上後，若不是任何既有音節的開頭（例如 ㄓ＋ㄧ），就立即切開。
  目前這種情況會讓整個音節無聲消失。
- 接上後仍是合法音節（ㄕ＋ㄨㄛ、ㄊㄧ＋ㄢ）時維持相連，要分開請按空白鍵或聲調鍵。

停在未完成音節時按 Enter（只影響 Google 引擎）：

- 第一次 Enter 只把該音節轉成字，留在組字區。第二次 Enter 才整句送出。
- 查無此音時保留注音並發出提示（`Bell`），不丟棄，也不送出。

送出與 Tab：

- `commit()` 直接使用目前顯示的那一筆 `Outcome`，不重新轉換。
  現有流程在按過 Tab 後會先固定差異再重新轉換，可能送出與畫面不同的字，Google 引擎不可沿用。
- 按過 Tab 又繼續打字時，把當時顯示的整句固定下來，後面新增的音節照常轉換。

自動學習：

- 使用 Google 引擎時**不寫入**自動學習紀錄（單詞頻率與選字更正）。
  詞庫把「沒打聲調」與「一聲」存成相同的值，寫入會把「是」記成一聲，
  長期干擾標準引擎的選字，事後也難以清理。
- 手動加詞仍然可用。儲存前以本機詞庫中該字符合輸入的讀音補上聲調，
  有多個可能讀音時沿用輸入的音節。

### 2. 分段

以下位置會切開，各段分別查詢：

- 非音節符號（標點、英數）。
- 使用者選過字的範圍。手動選的詞（`Manual`）與同一詞中連帶固定的字（`Auto`）都視為固定，不送查詢。
  選字後左右剩下的部分，直接把已顯示的結果切開沿用並寫入快取，不重新查詢，
  所以選字不會造成其他字跳動。
- 使用者標記的斷點（`Gap::Break`）。
- 一段滿 20 個音節。從段首固定每 20 個切一次，已完成的段不會因為後面繼續打字而改變。

每段附上前文：同一組字區內，該段左邊最多 10 個字的**目前顯示結果**，遇到非中文字就停止。
不讀取 App 文件中已經存在的文字。前文是快取鍵的一部分。

整段只有一個音節且沒有前文時不查詢，直接用本機結果。

### 3. 音節轉拼音

- 寫成核心內的純函式，由 `Syllable` 直接轉成漢語拼音，忽略聲調。
- 特殊規則：ㄋㄩ→`nv`、ㄌㄩ→`lv`、ㄋㄩㄝ→`nue`、ㄌㄩㄝ→`lue`、
  ㄐㄑㄒ＋ㄩ→`ju/qu/xu`、零聲母補 `y/w`、ㄓㄔㄕㄖㄗㄘㄙ 單獨時補 `i`。
- 以單元測試窮舉詞庫中出現的所有音節，確認每個都有對應，
  並用現有的 `PinyinVariant::HanyuPinyin` 反向解析驗證（兩可的音節另列清單）。
- 只打聲母等不完整音節照規則送出，Google 可以處理（`n'h` 得到「您好」）。

### 4. 驗證與合併

Google 的首選要符合全部條件才採用，否則該段用本機結果：

1. 字數（grapheme）等於該段音節數。
2. 每個字都能在本機詞庫以該位置的音節查到（模糊比對）。使用者有打的聲調因此成為限制，
   Google 選了聲調不符的字就不會採用。

採用後以本機詞庫切成詞（`Interval`）：取詞數最少的切法，查不到的字自成一詞。
切詞結果用於底線顯示與游標選字。`Gap::Glue` 的處理與 `ChewingEngine` 相同。

輸出的 `Vec<Outcome>`：第 0 筆為合併結果，後面接本機引擎的結果並去除重複，
所以按 Tab 可以切回本機選字。Google 沒有可用結果時，就只有本機結果。

為了避免每打一字畫面就在兩種結果間跳動：目前這段還沒有回應時，
找出同一段起點、同前文、**最長的已快取前綴**沿用，只有後面新增的音節用本機結果。

自訂詞優先（選項，預設開啟）：

- 開啟時，採用 Google 結果後再比對使用者詞庫。該段內有兩個音節以上的自訂詞，
  音節相符就以自訂詞取代，從左到右、較長者優先。
- 關閉時一律以 Google 為準。
- 選項說明要提到：自訂詞若與常用詞同音，常用詞也會被取代，不打聲調時更容易發生。
- 核心以 `EditorOptions::remote_prefer_user_phrases: bool` 表示。

### 5. GoogleClient（chewing-cloud）

- 一條工作執行緒與一條保持連線。啟用時先預熱連線。
- 新請求到達時，同一段落尚未送出的舊請求直接丟棄，只送最新的。
- 單次逾時 1 秒。連續失敗 3 次後暫停 30 秒，之後每次失敗加倍，上限 10 分鐘。
  HTTP 429、403 或回應格式不符，視同連續失敗 3 次。
- 使用作業系統的憑證庫，並支援系統或環境變數的代理伺服器。
- User-Agent 使用一般名稱，不含使用者或專案資訊，不送 cookie。
- 記錄檔不寫入注音、拼音、前文或結果，只記狀態碼、耗時與音節數。
- 端點網址與代碼集中在一處常數，方便端點變動時修改。

### 6. Windows（windows-chewing-tsf、windows-chewing-preferences）

**背景程式 `chewing_tip_host.exe`**（重新加入，無 UI）：

- 以現有的 varlink 格式提供一個新方法 `im.chewing.cloud.Convert`，一問一答。
  參數為拼音陣列與前文；回應為文字（空字串代表查無可用結果），失敗時以 `error` 回覆。
- 過時請求的取捨（`retain`）在 DLL 端的佇列完成，每個連線同時只有一個查詢，因此不需要經過管道。
- 所有連線共用同一個查詢器與斷路器，每個連線一條執行緒。
- 每位使用者一個執行個體，管道名稱與權限沿用 `create_pipe_listener`。
- 拒絕超過 64 個音節、前文超過 64 字或格式不符的請求。單一訊息上限 64 KiB，超過就中斷連線。
- 啟動時若設定未使用 Google 引擎就立即結束，使用時則**常駐**，讓無法自行啟動程式的沙箱 App 隨時能連上。
  執行中每 5 秒檢查設定檔，關閉後自行結束。
- 啟動來源有三個：登入啟動項目、設定程式儲存後、DLL 連不上時。
  DLL 只在一般權限、非沙箱、非 MSIX 的 App 內啟動它，避免背景程式繼承到過高或過低的權限。
- 啟動時不繼承 App 的控制代碼，環境變數只傳必要的幾個（至少要有 `SystemRoot`）。
- `--stop` 要求執行中的背景程式結束，供安裝檔使用。
- 記錄器必須套用 `chewing_cloud::is_log_safe`，也不可記錄收到的參數。
- 不負責更新檢查或 UI，那些維持現狀。

**DLL**：

- `IpcConverter` 實作 `RemoteConverter`，以專屬執行緒讀寫管道，UI 執行緒只碰佇列。
  未使用 Google 引擎時不建立執行緒。任何失敗都靜默使用本機結果，30 秒後才重試。
- 通知方式：在 TSF 執行緒建立 message-only 視窗，管道執行緒用 `PostMessage` 通知，
  視窗程序確認 `remote_pending()` 後，對目前組字的 `ITfContext` 要求編輯工作階段。
  只有在工作階段獲准、進入 `DoEditSession` 後才呼叫 `apply_remote()` 並寫入文字。
  App 拒絕時什麼都不改，下次按鍵時再試。
- DLL 卸載（`Deactivate`）前必須先停止並等待管道執行緒結束、銷毀視窗。讀寫管道要能隨時取消。
- `apply_runtime_config` 會重建 `Editor`，重建後要重新注入傳輸層，並重新套用暫停狀態。

**背景程式的身分檢查**：避免其他程式假冒背景程式收取輸入內容。
執行檔必須位於 64 位元 Program Files 的 `ChewingTextService\chewing_tip_host.exe`（只有系統管理員能寫入）。
目錄從 `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion` 的 64 位元檢視讀取，
不採用環境變數，32 位元 DLL 也能取得正確位置。
原本「有受信任的簽章也接受」的條件取消：任何已簽章的程式都會通過，而且驗章可能連網，會卡住卸載。

**設定**：

- `conv_engine = 3` 代表 Google 引擎，預設值維持 1。舊版程式遇到 3 會當成標準引擎。
- 新設定 `google_prefer_user_phrases`（自訂詞優先於 Google），預設為真。
- 開關都放在設定程式：「模式」選單加入「Google 選詞（需要網路）」，下方加勾選項「自訂詞優先於 Google」，
  未選擇 Google 選詞時停用。輸入法選單不加入開關，避免在別的 App 內顯示同意視窗，或在 MSIX App 中寫不回設定檔。
- 由其他模式切換成 Google 選詞時（包含匯入設定檔），先說明會傳送哪些內容，同意後才選取。
- 設定程式從上游開 fork，相依改用本機的 windows-chewing-tsf 與 libchewing。

**安裝檔**：`windows-chewing-tsf.wxs`、`build-installer-x64.ps1`、`xtask` 加入背景程式與登入啟動項目，
安裝、升級與解除安裝時先結束背景程式。`build-installer-x64.ps1` 可從原始碼建置設定程式。
nix 的建置檔不更新（使用者不用，也無法在本機驗證）。

### 7. Linux 與 macOS（fcitx5-chewing）

C API 新增（`google` feature 未開啟時仍匯出，但回傳錯誤）：

- `chewing.conversion_engine` 接受 `3`（`GOOGLE_CONVERSION_ENGINE`）。
- `chewing.remote_suspended`（0／1）：暫停對外查詢。
- `chewing.remote_prefer_user_phrases`（0／1）：自訂詞是否優先，預設 1。
- `chewing_set_remote_notifier(ctx, callback, data)`：callback 可能在其他執行緒被呼叫。
- `chewing_remote_pending(ctx)`、`chewing_remote_apply(ctx)`：對應核心的兩個方法，1 為真。
- 三個平台的匯出符號檔要同步更新。CMake 以選項 `WITH_GOOGLE` 控制，預設關閉。

`chewing_delete` 要先停止工作執行緒，確保之後不會再呼叫 callback。

fcitx5-chewing 的修改：

- 設定新增「使用 Google 選字」（預設關閉，寫明會傳送輸入內容）與「自訂詞優先於 Google」（預設開啟）。
- callback 透過 fcitx 的 `EventDispatcher` 回到主執行緒，呼叫 `chewing_remote_apply`，
  有變化時對目前焦點的 `InputContext` 執行 `updateUI`。
- 從 `github.com/fcitx/fcitx5-chewing` 的 5.1.13（`60096e8`）開 fork，Linux 與 macOS 共用。libchewing 與 fcitx5-chewing 要一起編譯安裝，
  詞庫使用新版格式（`static_*.bin`），必要時以 `CHEWING_PATH` 指定位置。

fcitx5 本身是獨立行程，所以不需要另外的背景程式。

### 8. 隱私

- 預設關閉，開啟前要使用者同意。
- 送出的內容只有：目前組字區的拼音，以及組字區內的前文。英數、符號、
  App 名稱、文件內容、使用者詞庫與歷史都不送。
- 以下情況暫停查詢：
  - Windows：輸入範圍為密碼、PIN 或私密（`IS_PASSWORD`、`IS_NUMERIC_PASSWORD`、
    `IS_NUMERIC_PIN`、`IS_ALPHANUMERIC_PIN`、`IS_PRIVATE`），
    或以安全模式啟用。讀不到輸入範圍時視為一般欄位。
  - fcitx5：`CapabilityFlag::Password` 或 `CapabilityFlag::Sensitive`。
- README 的隱私政策補上這個選用功能的說明。

## 實作順序

每個階段各寫一份實作計畫，前一階段驗收後再開始下一階段。

1. **libchewing**：先做音節轉拼音、切音節與評測工具，確認 200 句的門檻後，
   再做核心引擎的非同步部分與 `chewing-cloud`。門檻沒過就先停下來討論。
2. **Windows**：背景程式、DLL、設定程式、安裝檔。完成後使用者即可日常試用。
3. **Linux**：C API 與 fcitx5-chewing。
4. **macOS**：建置、安裝與驗證，程式碼與第 3 階段共用。

第 2 階段一開始先做可行性驗證：在 AppContainer 類 App 中確認能連上管道，
也能查詢背景程式的路徑。做不到時，這類 App 改用本機結果，不影響其他 App。

## 驗證

- 單元測試（不連網，用假的 `RemoteConverter`）：
  - 音節轉拼音窮舉、分段規則、前文截取。
  - 字數不符、聲調不符、空回應都退回本機結果。
  - 選字後，左右其他字不變，也不會重新查詢。
  - 按過 Tab 後送出，內容與畫面一致。
  - 兩段式 Enter，以及查無此音時保留注音。
  - 自訂詞優先開啟與關閉的結果。
  - 使用 Google 引擎後，歷史檔內容不變。
  - 選字中或按過 Tab 時，`remote_pending` 為假。未呼叫 `apply_remote` 前顯示不變。
  - 回應順序顛倒、過時回應、最長前綴沿用。
  - 未注入傳輸層時，所有音節都切對的輸入與 `FuzzyChewingEngine` 的轉換結果相同。
- `chewing-cloud` 以本機假伺服器測試逾時、429、格式錯誤、斷路器與恢復。
- 評測工具：固定題庫至少 200 句，分有聲調與無聲調，
  **以模擬按鍵的方式輸入**（直接餵切好的音節看不出黏字問題），輸出各引擎的整句與單字正確率。
  需手動執行，不放進 CI。題庫讀音用台灣讀音並經人工檢查。
  **驗收門檻：無聲調時，Google 引擎整句正確率高於 `FuzzyChewingEngine`；
  有聲調時，不低於 `ChewingEngine`。** 有聲調未達標時回來討論，不自行放寬。
- 按鍵處理時間：Google 引擎開啟時，每次按鍵處理時間的中位數
  與 `FuzzyChewingEngine` 相差不超過 5 ms，斷網時也一樣。
- Windows 手動驗證：記事本、Chrome、Word、一個 UWP App、一個 32 位元 App。
  測試打字、選字、Tab、斷網、結束背景程式、密碼欄、切換視窗時回應才到。
- Linux 在 VirtualBox 的 `Ubuntu 24` 驗證，macOS 在 Mac mini 驗證。

## 已知限制

- 端點失效時只剩本機結果，等同現在的模糊模式。
- 少數台灣特有讀音（如攜 ㄒㄧ）Google 不認得，可能選到同音的其他詞，需要手動選字。
- 無法分辨「沒打聲調」與「一聲」，所以一聲不會成為驗證條件。
- 不打聲調時，少數相鄰音節會黏在一起（是我／說、提案／天），要按空白鍵或聲調鍵分開。
- Google 引擎不會從平常的選字學習，同樣的錯字要靠手動加詞解決。
- 回應到達時，最後幾個字可能會變動一次。

## 使用者已決定

- 採用做法 A，支援 Windows、Linux、macOS，從 Windows 開始。
- 停在未完成音節時，第一次 Enter 轉成字，第二次才送出。
- 自訂詞與 Google 衝突時的優先權做成選項。
- 第二階段納入設定程式。
- 只推送到自己的 Gitea（`rookie`），上游只拉回來合併。

## 由 AI 代為決定、請使用者過目

- 「自訂詞優先」預設開啟。
- 使用 Google 引擎時不寫入自動學習紀錄。
- 會黏字的少數情況由使用者按空白鍵分開，不自動猜測。
- 送出時不等待 Google，以畫面上的內容為準。
- 開啟 Google 選字後，背景程式 `chewing_tip_host.exe` 會常駐。
- 開關只放在設定程式，輸入法選單不加開關（第二階段修訂）。
- 背景程式的身分檢查只認安裝位置，不再接受簽章（第二階段修訂）。
- macOS 採用 fcitx5，不自製原生輸入法。

## 交由實作者決定

- HTTP 與 TLS 套件、快取容量與淘汰方式。
- 評測工具的形式（`tools` 子命令或獨立程式）。
- 內部型別與測試命名、背景程式的執行緒配置。

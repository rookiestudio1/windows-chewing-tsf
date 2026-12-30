#Requires -Version 7
<#
.SYNOPSIS
  編譯 x86_64 版新酷音輸入法 (TSF) 並打包成 MSI 安裝檔（不含 ARM64）。

.DESCRIPTION
  流程：
    1. 以 MSVC 編譯 chewing_tip.dll / tsfreg.exe（x86_64），預設也編譯 32 位元 chewing_tip.dll
       （x64 Windows 上的 32 位元程式需要它才能打中文）。
    2. 從本機 libchewing（-LibchewingDir）編譯 chewing-cli.exe（x86_64），與輸入法使用同一份 libchewing。
    3. 從 -PreferencesDir 編譯設定程式 ChewingPreferences.exe，從 -EditorDir 編譯詞庫編輯器
       chewing-editor.exe，並從 -ComponentsDir 複製其餘外部元件（WebView2Loader.dll）。
    4. 準備詞庫（沿用 -ComponentsDir\Dictionary，沒有就從 nix\libchewing-data.nix 記載的網址下載並驗證雜湊）。
    5. 從版本控制中的 installer\windows-chewing-tsf.wxs 產生只含 x64 的 wxs，用 wix 打包。

  暫存目錄為 build\installer-x64（每次重建），不會動到 build\installer。

.PARAMETER NoX86
  不打包 32 位元 chewing_tip.dll（32 位元程式將無法使用新酷音）。

.PARAMETER SkipBuild
  不重新編譯，直接使用 target 目錄中現有的 release 產物（含 libchewing 的 chewing-cli.exe、設定程式與詞庫編輯器）。

.PARAMETER LibchewingDir
  本機 libchewing 原始碼目錄，預設為 ..\libchewing（與 Cargo.toml 的 path 依賴相同）。

.PARAMETER PreferencesDir
  設定程式 windows-chewing-preferences 的原始碼目錄，預設為 ..\windows-chewing-preferences。
  目錄不存在時改用 -ComponentsDir 內的 ChewingPreferences.exe。

.PARAMETER EditorDir
  詞庫編輯器 windows-chewing-editor 的原始碼目錄，預設為 ..\windows-chewing-editor。
  目錄不存在時改用 -ComponentsDir 內的 chewing-editor.exe。

.PARAMETER UpdateVersion
  依 git 紀錄重新產生版本檔（同 nix\version.sh，但保證比目前的版本檔新），會修改版本控制中的
  tip\rc\version.rc、installer\version.json、installer\version.wxi。

.PARAMETER VersionSuffix
  覆寫 DLL 檔名後綴（chewing_tip_x64_<後綴>.dll），只影響這次打包的 wxs。

.PARAMETER ComponentsDir
  外部元件所在目錄，預設為 build\installer。

.PARAMETER OutputDir
  MSI 輸出目錄，預設為 dist。

.EXAMPLE
  .\build-installer-x64.ps1
.EXAMPLE
  .\build-installer-x64.ps1 -UpdateVersion
#>
[CmdletBinding()]
param(
  [switch]$NoX86,
  [switch]$SkipBuild,
  [switch]$UpdateVersion,
  [string]$VersionSuffix,
  [string]$ComponentsDir,
  [string]$OutputDir,
  [string]$LibchewingDir,
  [string]$PreferencesDir,
  [string]$EditorDir
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$Root = $PSScriptRoot
Set-Location $Root

if (-not $ComponentsDir) { $ComponentsDir = Join-Path $Root 'build\installer' }
if (-not $OutputDir) { $OutputDir = Join-Path $Root 'dist' }
if (-not $LibchewingDir) { $LibchewingDir = Join-Path $Root '..\libchewing' }
$LibchewingDir = [IO.Path]::GetFullPath($LibchewingDir)
$LibchewingManifest = Join-Path $LibchewingDir 'Cargo.toml'
if (-not (Test-Path $LibchewingManifest)) {
  throw "找不到本機 libchewing：$LibchewingManifest（請用 -LibchewingDir 指定位置）"
}

if (-not $PreferencesDir) { $PreferencesDir = Join-Path $Root '..\windows-chewing-preferences' }
$PreferencesDir = [IO.Path]::GetFullPath($PreferencesDir)
$BuildPreferences = Test-Path (Join-Path $PreferencesDir 'src-tauri\Cargo.toml')
if (-not $EditorDir) { $EditorDir = Join-Path $Root '..\windows-chewing-editor' }
$EditorDir = [IO.Path]::GetFullPath($EditorDir)
$BuildEditor = Test-Path (Join-Path $EditorDir 'src-tauri\Cargo.toml')
$OriginalRustFlags = $env:RUSTFLAGS

$X64Target = 'x86_64-pc-windows-msvc'
$X86Target = 'i686-pc-windows-msvc'
$Stage = Join-Path $Root 'build\installer-x64'

# 執行外部程式，失敗時中止（$ErrorActionPreference 攔不到原生程式的結束碼）
function Invoke-Native {
  param([string]$Exe, [string[]]$Arguments)
  Write-Host "> $Exe $($Arguments -join ' ')" -ForegroundColor DarkGray
  & $Exe @Arguments
  if ($LASTEXITCODE -ne 0) {
    throw "$Exe 執行失敗，結束碼 $LASTEXITCODE"
  }
}

function Write-Step([string]$Message) {
  Write-Host "`n=== $Message ===" -ForegroundColor Cyan
}

# 編譯 Tauri 程式（設定程式與詞庫編輯器），回傳執行檔的路徑
function Build-TauriApp([string]$Dir, [string]$ExeName) {
  $exe = Join-Path $Dir "src-tauri\target\release\$ExeName"
  if (-not $SkipBuild) {
    # 前面為了靜態連結 CRT 改過 RUSTFLAGS，這些程式維持原本的編譯方式
    $env:RUSTFLAGS = $OriginalRustFlags
    Push-Location $Dir
    try {
      Invoke-Native $npm.Source @('ci') | Out-Host
      Invoke-Native $npm.Source @('run', 'tauri', 'build', '--', '--no-bundle') | Out-Host
    } finally {
      Pop-Location
    }
  }
  if (-not (Test-Path $exe)) {
    throw "找不到 $exe（請先不加 -SkipBuild 執行一次）"
  }
  return $exe
}

# 依 git 紀錄產生版本字串（對應 nix\version.sh）
function Get-GitVersion {
  $shallow = (& git rev-parse --is-shallow-repository).Trim()
  if ($shallow -ne 'false') { throw '淺層 clone 無法計算版本號' }
  $count = [int](& git rev-list --count --first-parent HEAD).Trim()
  # 合併上游後，主線的提交數可能比已經安裝的版本小。版本變舊會無法升級，所以至少比上次多 1
  $previous = Get-Content (Join-Path $Root 'installer\version.json') -Raw | ConvertFrom-Json
  $count = [Math]::Max($count, [int]($previous.product_version -split '\.')[2] + 1)
  if ($count -ge 65536) { throw '提交數超過 MSI 版本欄位上限' }
  $date = (& git log -1 --format=%cs).Trim()
  $yy = $date.Substring(2, 2)
  $mm = $date.Substring(5, 2)
  [pscustomobject]@{
    Version    = "$yy.$mm.$count"
    Suffix     = "${yy}_${mm}_$count"
    VersionBin = "$yy,$mm,$count"
    Year       = $date.Substring(0, 4)
    Month      = $mm
    Day        = $date.Substring(8, 2)
  }
}

# 以 UTF-8（無 BOM）、LF 換行寫檔，與 version.sh 產生的格式一致
function Write-Utf8File([string]$Path, [string]$Content) {
  [IO.File]::WriteAllText($Path, $Content.Replace("`r`n", "`n"), [Text.UTF8Encoding]::new($false))
}

function Update-VersionFiles {
  $v = Get-GitVersion
  Write-Host "版本：$($v.Version)（後綴 $($v.Suffix)）"
  Write-Utf8File (Join-Path $Root 'tip\rc\version.rc') @"
#define VER_FILEVERSION             $($v.VersionBin),0
#define VER_FILEVERSION_STR         "$($v.Version)\0"
#define VER_PRODUCTVERSION          $($v.VersionBin),0
#define VER_PRODUCTVERSION_STR      "$($v.Version)\0"
#define ABOUT_CAPTION_WITH_VER      "關於新酷音輸入法 ($($v.Version))\0"
#define ABOUT_VERSION_STR           "版本：$($v.Version)\0"
#define ABOUT_RELEASE_DATE_STR      "發行日期：$($v.Year) 年 $($v.Month) 月 $($v.Day) 日\0"
#define PREFS_TITLE_WITH_VER        "設定新酷音輸入法 ($($v.Version))\0"

"@
  Write-Utf8File (Join-Path $Root 'installer\version.json') @"
{
  "product_version": "$($v.Version)",
  "build_date": "$($v.Year) 年 $($v.Month) 月 $($v.Day) 日"
}

"@
  Write-Utf8File (Join-Path $Root 'installer\version.wxi') @"
<?xml version="1.0" encoding="UTF-8"?>
<Include>
    <?define Version = "$($v.Version)"?>
    <?define VersionSuffix = "$($v.Suffix)"?>
</Include>

"@
}

# 從 nix\libchewing-data.nix 取得詞庫下載網址與 SRI 雜湊
function Get-DictionaryData([string]$Dest) {
  $nix = Get-Content (Join-Path $Root 'nix\libchewing-data.nix') -Raw
  if ($nix -notmatch 'url\s*=\s*"([^"]+)"') { throw '找不到詞庫下載網址' }
  $url = $Matches[1]
  if ($nix -notmatch 'hash\s*=\s*"sha256-([^"]+)"') { throw '找不到詞庫雜湊' }
  $expected = ([Convert]::FromBase64String($Matches[1]) | ForEach-Object { $_.ToString('x2') }) -join ''

  $tmp = Join-Path ([IO.Path]::GetTempPath()) ("libchewing-data-" + [guid]::NewGuid())
  New-Item -ItemType Directory $tmp | Out-Null
  try {
    $zip = Join-Path $tmp 'data.zip'
    Write-Host "下載詞庫：$url"
    Invoke-WebRequest -Uri $url -OutFile $zip
    $actual = (Get-FileHash $zip -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $expected) { throw "詞庫雜湊不符：預期 $expected，實際 $actual" }
    $extract = Join-Path $tmp 'x'
    Expand-Archive $zip -DestinationPath $extract
    # 對應 nix 的 unzip -j：不保留子目錄
    Get-ChildItem $extract -Recurse -File | Copy-Item -Destination $Dest
  } finally {
    Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
  }
}

# 由原始 wxs 移除 ARM64 相關元件，產生只含 x64（與選擇性 x86）的 wxs
function New-X64Wxs([string]$Source, [string]$Dest, [bool]$IncludeX86) {
  $xml = [xml]::new()
  $xml.PreserveWhitespace = $true
  $xml.Load($Source)
  $ns = [Xml.XmlNamespaceManager]::new($xml.NameTable)
  $ns.AddNamespace('w', 'http://wixtoolset.org/schemas/v4/wxs')

  $toRemove = @(
    # ARM64X 轉發 DLL 與 ARM64 DLL
    "//w:Component[w:File[@Id='x64.chewing_tip.dll']]",
    "//w:Component[w:File[@Id='x64.chewing_tip_arm64.dll']]",
    "//w:Component[@Id='ServerChewingTipArm64X']"
  )
  if (-not $IncludeX86) {
    $toRemove += "//w:StandardDirectory[@Id='ProgramFilesFolder']"
  }
  foreach ($xpath in $toRemove) {
    $node = $xml.SelectSingleNode($xpath, $ns)
    if (-not $node) { throw "wxs 中找不到 $xpath，原始 wxs 可能已變更，請更新本腳本" }
    [void]$node.ParentNode.RemoveChild($node)
  }

  # 確認 x64 註冊元件仍在
  if (-not $xml.SelectSingleNode("//w:Component[@Id='ServerChewingTipX64']", $ns)) {
    throw 'wxs 中找不到 ServerChewingTipX64'
  }

  $settings = [Xml.XmlWriterSettings]::new()
  $settings.Encoding = [Text.UTF8Encoding]::new($false)
  $writer = [Xml.XmlWriter]::Create($Dest, $settings)
  try { $xml.Save($writer) } finally { $writer.Dispose() }
}

# ---------------------------------------------------------------------------

Write-Step '檢查工具'
foreach ($tool in 'cargo', 'git') {
  if (-not (Get-Command $tool -ErrorAction SilentlyContinue)) { throw "找不到 $tool" }
}
$wix = Get-Command wix -ErrorAction SilentlyContinue
$wixExe = if ($wix) { $wix.Source } else { 'C:\Program Files\WiX Toolset v7.0\bin\wix.exe' }
if (-not (Test-Path $wixExe)) {
  throw '找不到 wix，請執行：winget install WiXToolset.WiXCLI'
}
Write-Host "wix：$wixExe"

$externals = @('WebView2Loader.dll')
# 官方 Node.js 提供 npm.cmd，部分版本管理工具只提供 npm.exe
$npm = Get-Command npm.cmd, npm.exe -ErrorAction SilentlyContinue | Select-Object -First 1
if (-not $BuildPreferences) {
  $externals += 'ChewingPreferences.exe'
  Write-Warning "找不到設定程式原始碼：$PreferencesDir，改用 $ComponentsDir 內的版本"
  Write-Warning '這個版本的設定程式可能仍有「模式」選單，但輸入法固定使用即時候選'
}
if (-not $BuildEditor) {
  $externals += 'chewing-editor.exe'
  Write-Warning "找不到詞庫編輯器原始碼：$EditorDir，改用 $ComponentsDir 內的版本"
  Write-Warning '這個版本若比已經安裝的舊，升級後編輯器會消失'
}
if (($BuildPreferences -or $BuildEditor) -and -not $SkipBuild -and -not $npm) {
  throw '找不到 npm，無法編譯設定程式與詞庫編輯器'
}
$missing = $externals | Where-Object { -not (Test-Path (Join-Path $ComponentsDir $_)) }
if ($missing) {
  throw "外部元件缺少：$($missing -join ', ')（請放到 $ComponentsDir，或用 -ComponentsDir 指定位置）"
}

if ($UpdateVersion) {
  Write-Step '更新版本檔'
  Update-VersionFiles
}

$targets = @($X64Target)
if (-not $NoX86) { $targets += $X86Target }

if (-not $SkipBuild) {
  Write-Step "編譯 ($($targets -join ', '))"
  $installed = & rustup target list --installed
  foreach ($t in $targets) {
    if ($installed -notcontains $t) { Invoke-Native 'rustup' @('target', 'add', $t) }
  }
  $env:RUSTFLAGS = '-Ctarget-feature=+crt-static'
  # 一次 cargo 呼叫編譯所有 target，讓 cargo 自行平行處理
  $cargoArgs = @('build', '--release', '-p', 'chewing_tip', '-p', 'tsfreg')
  foreach ($t in $targets) { $cargoArgs += @('--target', $t) }
  Invoke-Native 'cargo' $cargoArgs
}

Write-Step '準備 chewing-cli'
# 每次都從本機 libchewing 編譯（cargo 會增量編譯），確保與輸入法讀寫的資料格式一致
if (-not $SkipBuild) {
  $env:RUSTFLAGS = '-Ctarget-feature=+crt-static'
  Invoke-Native 'cargo' @('build', '--release', '--manifest-path', $LibchewingManifest,
    '-p', 'chewing-cli', '--target', $X64Target)
}
$cli = Join-Path $LibchewingDir "target\$X64Target\release\chewing-cli.exe"
if (-not (Test-Path $cli)) {
  throw "找不到 chewing-cli：$cli（請先不加 -SkipBuild 執行一次）"
}
Write-Host "chewing-cli：$cli（$((& $cli --version).Trim())）"

if ($BuildPreferences) {
  Write-Step '準備設定程式'
  $preferences = Build-TauriApp $PreferencesDir 'ChewingPreferences.exe'
}
if ($BuildEditor) {
  # 每次都從原始碼編譯。沿用舊檔可能比已經安裝的版本舊，Windows Installer 會略過舊檔，
  # 再隨著舊產品移除新檔，升級後編輯器就消失了
  Write-Step '準備詞庫編輯器'
  $editor = Build-TauriApp $EditorDir 'chewing-editor.exe'
}

Write-Step '建立暫存目錄'
if (Test-Path $Stage) { Remove-Item $Stage -Recurse -Force }
foreach ($d in 'x64', 'x86', 'Dictionary') {
  New-Item -ItemType Directory (Join-Path $Stage $d) -Force | Out-Null
}

foreach ($f in 'version.wxi', 'version.json') {
  Copy-Item (Join-Path $Root "installer\$f") $Stage
}
if ($VersionSuffix) {
  $wxi = Join-Path $Stage 'version.wxi'
  $text = (Get-Content $wxi -Raw) -replace '(VersionSuffix\s*=\s*")[^"]*(")', "`${1}$VersionSuffix`${2}"
  Write-Utf8File $wxi $text
}
New-X64Wxs (Join-Path $Root 'installer\windows-chewing-tsf.wxs') (Join-Path $Stage 'windows-chewing-tsf.wxs') (-not $NoX86)

$x64Out = Join-Path $Root "target\$X64Target\release"
$x86Out = Join-Path $Root "target\$X86Target\release"
Copy-Item (Join-Path $x64Out 'chewing_tip.dll') (Join-Path $Stage 'x64\chewing_tip_x64.dll')
Copy-Item (Join-Path $x64Out 'tsfreg.exe') $Stage
if (-not $NoX86) {
  Copy-Item (Join-Path $x86Out 'chewing_tip.dll') (Join-Path $Stage 'x86\chewing_tip.dll')
}
Copy-Item $cli $Stage
Copy-Item (Join-Path $Root 'tip\rc\im.chewing.Chewing.ico') (Join-Path $Stage 'chewing.ico')
foreach ($f in $externals) { Copy-Item (Join-Path $ComponentsDir $f) $Stage }
if ($BuildPreferences) { Copy-Item $preferences $Stage }
if ($BuildEditor) { Copy-Item $editor $Stage }

$dictSrc = Join-Path $ComponentsDir 'Dictionary'
$dictDest = Join-Path $Stage 'Dictionary'
$dictFiles = 'swkb.dat', 'symbols.dat', 'static_dict.bin', 'static_words.bin', 'static_lm.bin'
if ($dictFiles | Where-Object { -not (Test-Path (Join-Path $dictSrc $_)) }) {
  Get-DictionaryData $dictDest
} else {
  Copy-Item (Join-Path $dictSrc '*') $dictDest
}

# MSI 不接受 1980 年等過舊的時間戳記（詞庫壓縮檔內的檔案就是），統一更新
$now = Get-Date
Get-ChildItem $Stage -Recurse -File | ForEach-Object { $_.LastWriteTime = $now }

Write-Step '打包 MSI'
$wxiText = Get-Content (Join-Path $Stage 'version.wxi') -Raw
if ($wxiText -notmatch 'define\s+Version\s*=\s*"([^"]+)"') { throw '無法從 version.wxi 取得版本' }
$version = $Matches[1]

New-Item -ItemType Directory $OutputDir -Force | Out-Null
$msi = Join-Path (Resolve-Path $OutputDir) "windows-chewing-tsf-$version-x64.msi"
Push-Location $Stage
try {
  Invoke-Native $wixExe @('build', '-acceptEula', 'wix7', '-arch', 'x64', '-culture', 'zh-TW',
    '-o', $msi, '-pdbtype', 'none', 'windows-chewing-tsf.wxs')
} finally {
  Pop-Location
}

Write-Step '完成'
Get-Item $msi | Format-Table Name, Length, LastWriteTime -AutoSize
Write-Host "安裝檔：$msi" -ForegroundColor Green

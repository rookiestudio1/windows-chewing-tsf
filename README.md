# windows-chewing-tsf

Implement chewing in Windows via Text Services Framework:

* chewing_tip contains an implementation of Windows text service for libchewing.
* tsfreg contains TSF registration helper used in the installer.
* preferences contains the user preference and phrase editor GUI.

All parts are licensed under GPL-3.0-or-later license.

# Instant Candidates

Typing works the way phone keyboards do. This is always on. The bopomofo stays
visible in the document and the conversion is listed below it while you type.
Tones can be omitted.

- Arrow keys, Page Up/Down, Home: move the highlight.
- Enter: confirm the highlighted candidate. A candidate that covers everything
  typed is sent to the application. A leading word is fixed first, and the rest
  of the bopomofo can still be converted.
- Space: end the current syllable.
- Backspace: remove one symbol, or undo the last confirmed word.
- Esc: discard everything.
- Shift and a letter: start an English word. See below.

Only layouts with one symbol per key are supported: standard, IBM, GinYieh, ET
(41 keys), and the standard layout on Dvorak, Carpalx, Colemak, or Workman.
Other layouts are no longer offered, and settings that use them fall back to standard.
Selections are not learned in this mode. Press Ctrl and a digit to add the last
characters as a phrase.

## Next word prediction

After Chinese text is sent, up to five words that may come next are listed below
the cursor. For example, "要去吃晚" is followed by "餐" and "飯".

- Down: enter the list. Then use the arrow keys to move and Enter to add the
  highlighted word. The next prediction follows. Esc closes the list, and Up on
  the first row leaves it.
- Any other key closes the list and works as usual. This includes Enter and
  Space as long as the list has not been entered.

Only the last three characters sent with this input method are used. The
document is not read, and nothing is learned from the chosen words. Turn off
"預測下個字" in the preferences program to disable it.

## English words

On the standard layout (also on Dvorak, Carpalx, Colemak, or Workman) the same
keys are read as English too, so there is no need to switch modes:

- A known English word is listed first, unless the keys also spell exactly one
  Chinese word. `google` gives "google"; `by` gives "日子" first, then "by".
- Short words that also spell Chinese, like `you`, are English when they are next
  to other English words: `how are you`.
- Words of four letters or more are found inside a sentence, for example
  "今天meeting改期".
- Other letters are listed last on the first page. To type a name, hold Shift
  for the first letter: `Claude`. A letter followed by complete bopomofo, such
  as "T恤", stays Chinese.
- Space ends an English word. It is only inserted between two English words.
- Choosing an English word that was not first makes it first from then on.
  Choosing the Chinese candidate instead undoes that. These words are kept in
  `%USERPROFILE%\Chewing\v4\english_words.txt`, one per line, which can be
  edited or deleted. Nothing is recorded or undone when "自動學習常用詞" is off.

A single capital letter now waits for Enter. The word list comes from SCOWL; see
`src/editor/data/english-LICENSE.txt` in libchewing.

# Chinese and English mode

Switching to English in one program also applies to the other programs, and the
other way around. Turn off "所有程式共用中英文狀態" in the preferences program to
keep a separate mode for each program. The mode is kept until you sign out; after
that, "預設以英文模式啟動" decides the first mode. When Caps Lock switches the mode,
this option has no effect.

# Colors

Set "色彩佈景主題" to "跟隨 Windows" in the preferences program to use the app mode
(light or dark) and the accent color of Windows. Changes in Windows apply the
next time the candidate window appears.

# Development

## Tool Requirements

**Build natively on Windows using MSVC**

* [Build Tools for Visual Studio 2022](https://visualstudio.microsoft.com/downloads/#build-tools-for-visual-studio-2022)
* [NodeJS Native](https://nodejs.org/)
* [Rust](https://rustup.rs/)

**Cross compile on Windows using MinGW-W64**

* [MSYS2](https://www.msys2.org/)
* [NodeJS Native](https://nodejs.org/)
* [Rust](https://rustup.rs/)

**Cross compile on Fedora using MinGW-W64**

* [NodeJS Native](https://nodejs.org/)
* [Rust](https://rustup.rs/)

## How to Build

* Get source from codeberg
    ```bash
    git clone https://codeberg.org/chewing/windows-chewing-tsf.git
    cd windows-chewing-tsf
    ```
* Use this xtask command to build the installer
    ```
    cargo xtask build-installer --target msvc --release
    cargo xtask download-components
    cargo xtask package-installer
    ```

## TSF References

* [Text Services Framework](http://msdn.microsoft.com/en-us/library/windows/desktop/ms629032%28v=vs.85%29.aspx)
* [Guidelines and checklist for IME development (Windows Store apps)](http://msdn.microsoft.com/en-us/library/windows/apps/hh967425.aspx)
* [Input Method Editors (Windows Store apps)](http://msdn.microsoft.com/en-us/library/windows/apps/hh967426.aspx)
* [Third-party input method editors](http://msdn.microsoft.com/en-us/library/windows/desktop/hh848069%28v=vs.85%29.aspx)
* [Strategies for App Communication between Windows 8 UI and Windows 8 Desktop](http://software.intel.com/en-us/articles/strategies-for-app-communication-between-windows-8-ui-and-windows-8-desktop)
* [TSF Aware, Dictation, Windows Speech Recognition, and Text Services Framework. (blog)](http://blogs.msdn.com/b/tsfaware/?Redirected=true)
* [Win32 and COM for Windows Store apps](http://msdn.microsoft.com/en-us/library/windows/apps/br205757.aspx)
* [Input Method Editor (IME) sample supporting Windows 8](http://code.msdn.microsoft.com/windowsdesktop/Input-Method-Editor-IME-b1610980)

## Windows ACL (Access Control List) references

* [The Windows Access Control Model Part 1](http://www.codeproject.com/Articles/10042/The-Windows-Access-Control-Model-Part-1#SID)
* [The Windows Access Control Model: Part 2](http://www.codeproject.com/Articles/10200/The-Windows-Access-Control-Model-Part-2#SidFun)
* [Windows 8 App Container Security Notes - Part 1](http://recxltd.blogspot.tw/2012/03/windows-8-app-container-security-notes.html)
* [How AccessCheck Works](http://msdn.microsoft.com/en-us/library/windows/apps/aa446683.aspx)
* [GetAppContainerNamedObjectPath function (enable accessing object outside app containers using ACL)](http://msdn.microsoft.com/en-us/library/windows/desktop/hh448493)
* [Creating a DACL](http://msdn.microsoft.com/en-us/library/windows/apps/ms717798.aspx)

# Code Signing Policy

This [project](https://signpath.org/projects/chewing-im/) is sponsored by SignPath. We use free code signing provided by [SignPath.io](https://about.signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

**People and roles:**

* Committers and reviewers: [Chewing core team](https://codeberg.org/org/chewing/teams/owners), [Windows Chewing maintainers](https://codeberg.org/org/chewing/teams/windows)
* Approvers: [Chewing core team](https://codeberg.org/org/chewing/teams/owners)

# Privacy Policy

This program will not transfer any information to other networked systems unless
specifically requested by the user or the person installing or operating it.

# Bug Report
Please report any issue to [here](https://codeberg.org/chewing/windows-chewing-tsf/issues).

//! 所有程式共用的中英文狀態。
//!
//! 狀態存在 TSF 的全域 compartment，同一位使用者登入期間的所有程式都讀得到。
//! 沙箱等限制可能讓讀寫失敗，這時各程式使用自己的狀態。

use log::debug;
use windows::Win32::UI::{
    Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, VIRTUAL_KEY, VK_CONTROL, VK_SPACE},
    TextServices::{ITfCompartment, ITfThreadMgr},
};
use windows_core::{GUID, Result};

/// 存放共用狀態的全域 compartment，1 為中文、0 為英文。
pub(super) const SHARED_LANG_MODE: GUID = GUID::from_u128(0x8f0b6a35_4c1d_4f0a_9a57_2d3e61c4b7f2);

fn compartment(thread_mgr: &ITfThreadMgr, id: &GUID) -> Result<ITfCompartment> {
    unsafe { thread_mgr.GetGlobalCompartment()?.GetCompartment(id) }
}

/// 讀取共用的狀態，真為中文。還沒有紀錄或無法讀取時回傳 `None`。
pub(super) fn load(thread_mgr: &ITfThreadMgr, id: &GUID) -> Option<bool> {
    let value = compartment(thread_mgr, id).and_then(|it| unsafe { it.GetValue() });
    match value {
        Ok(value) if value.is_empty() => None,
        Ok(value) => i32::try_from(&value).ok().map(|it| it != 0),
        Err(error) => {
            debug!("unable to read shared lang mode: {error:#}");
            None
        }
    }
}

/// 寫入共用的狀態。
pub(super) fn store(thread_mgr: &ITfThreadMgr, tid: u32, id: &GUID, chinese: bool) -> Result<()> {
    unsafe { compartment(thread_mgr, id)?.SetValue(tid, &i32::from(chinese).into()) }
}

/// 使用者是否正按著 Ctrl＋空白鍵。
///
/// 程式自行開關輸入法時也會收到相同的通知，以此區分。兩種按鍵狀態都看，
/// 因為不同程式收到通知的時間點，可能在該執行緒處理按鍵訊息之前。
pub(super) fn is_toggle_key_down() -> bool {
    let down = |key: VIRTUAL_KEY| unsafe {
        GetKeyState(key.0.into()) < 0 || GetAsyncKeyState(key.0.into()) < 0
    };
    down(VK_CONTROL) && down(VK_SPACE)
}

#[cfg(test)]
mod tests {
    use std::thread;

    use windows::Win32::{
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        },
        UI::TextServices::{CLSID_TF_ThreadMgr, ITfThreadMgr},
    };
    use windows_core::GUID;

    use super::{
        super::chewing::TsfLangMode::{self, *},
        load, store,
    };

    /// 在獨立的 TSF 執行緒中執行。
    fn on_tsf_thread<T: Send + 'static>(
        f: impl FnOnce(&ITfThreadMgr, u32) -> T + Send + 'static,
    ) -> T {
        thread::spawn(move || unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).unwrap();
            let thread_mgr: ITfThreadMgr =
                CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER).unwrap();
            let tid = thread_mgr.Activate().unwrap();
            let ret = f(&thread_mgr, tid);
            thread_mgr.Deactivate().unwrap();
            ret
        })
        .join()
        .unwrap()
    }

    #[test]
    fn value_is_visible_to_other_threads() {
        // 每次使用新的 GUID，避免影響使用中的輸入法，也避免讀到上一次的結果
        let id = GUID::new().unwrap();
        assert_eq!(None, on_tsf_thread(move |tm, _| load(tm, &id)));
        for chinese in [true, false, true] {
            on_tsf_thread(move |tm, tid| store(tm, tid, &id, chinese)).unwrap();
            assert_eq!(Some(chinese), on_tsf_thread(move |tm, _| load(tm, &id)));
        }
    }

    #[test]
    fn closed_keyboard_stays_closed() {
        for (mode, chinese, expected) in [
            (Chinese, true, Chinese),
            (Chinese, false, English),
            (English, true, Chinese),
            (English, false, English),
            (DisabledChinese, false, DisabledEnglish),
            (DisabledEnglish, true, DisabledChinese),
        ] {
            assert_eq!(expected, mode.with_chinese(chinese), "{mode:?} {chinese}");
            assert_eq!(chinese, expected.is_chinese());
        }
    }

    #[test]
    fn shared_mode_wins_over_default() {
        for (shared, default_english, expected) in [
            (None, true, English),
            (None, false, Chinese),
            (Some(true), true, Chinese),
            (Some(false), false, English),
        ] {
            assert_eq!(expected, TsfLangMode::initial(shared, default_english));
        }
    }
}

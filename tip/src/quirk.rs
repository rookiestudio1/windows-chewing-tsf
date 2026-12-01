#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
use core::arch::asm;

use windows::Win32::{Foundation::MAX_PATH, System::LibraryLoader::GetModuleFileNameW};

pub(crate) struct Quirk {
    /// Application is not compatiable with our IMM32 patching
    pub skip_imm32_patch: bool,
}

impl Quirk {
    pub(crate) fn query() -> Option<Quirk> {
        let mut buffer = [0u16; MAX_PATH as usize];
        let len = unsafe { GetModuleFileNameW(None, &mut buffer[..]) as usize };
        if len == 0 {
            return None;
        }
        buffer[len - 1] = 0;
        let exe_path = String::from_utf16_lossy(&buffer[..(len as usize)]);
        if exe_path.ends_with(r"\MyAB.exe") {
            return Some(Quirk {
                skip_imm32_patch: true,
            });
        }
        None
    }
}

// ========= Floating Point Environment Normalization

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[inline]
unsafe fn stmxcsr() -> u32 {
    let mut mx: u32 = 0;
    unsafe {
        asm!(
            "stmxcsr dword ptr [{p}]",
            p = in(reg) &mut mx,
        );
    }
    mx
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
#[inline]
unsafe fn ldmxcsr(mx: u32) {
    unsafe {
        asm!(
            "ldmxcsr dword ptr [{p}]",
            p = in(reg) &mx,
        );
    }
}

#[cfg(target_arch = "x86")]
#[inline]
unsafe fn fnstcw() -> u16 {
    let mut cw: u16 = 0;
    unsafe {
        asm!(
            "fnstcw word ptr [{p}]",
            p = in(reg) &mut cw,
        );
    }
    cw
}

#[cfg(target_arch = "x86")]
#[inline]
unsafe fn fldcw(cw: u16) {
    unsafe {
        asm!(
            "fldcw word ptr [{p}]",
            p = in(reg) &cw,
        );
    }
}

/// 清除 x87 的例外旗標與待處理的例外（不會等待）
///
/// 宿主程式（例如 Delphi 程式）可能解除遮罩了 x87 例外，並在上一次浮點運算後
/// 留下尚未送出的例外。x87 的例外會在下一個「會等待」的指令（如 fldcw）才觸發，
/// 若在 TSF 的回呼中觸發，Windows 會回報 0xC000041D 並使程序崩潰。
/// 因此在變更控制字之前，必須先用不會等待的 fnclex 清掉它。
#[cfg(target_arch = "x86")]
#[inline]
unsafe fn fnclex() {
    unsafe {
        asm!("fnclex");
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
const MXCSR_RUST_DEFAULT: u32 = 0x1F80;

#[cfg(target_arch = "x86_64")]
pub struct FpGuard {
    saved_mxcsr: u32,
}

#[cfg(target_arch = "x86_64")]
impl FpGuard {
    /// Enter a "rust-standard" FP environment, restoring the
    /// host's (Delphi's) environment on drop.
    #[inline]
    pub fn enter() -> Self {
        let saved_mxcsr = unsafe { stmxcsr() };
        unsafe { ldmxcsr(MXCSR_RUST_DEFAULT) };
        FpGuard { saved_mxcsr }
    }
}

#[cfg(target_arch = "x86_64")]
impl Drop for FpGuard {
    #[inline]
    fn drop(&mut self) {
        unsafe { ldmxcsr(self.saved_mxcsr) }
    }
}

#[cfg(target_arch = "x86")]
pub struct FpGuard {
    saved_cw: u16,
    saved_mxcsr: u32,
}

#[cfg(target_arch = "x86")]
impl FpGuard {
    #[inline]
    pub fn enter() -> Self {
        let saved_cw = unsafe { fnstcw() };
        // fldcw 會觸發宿主留下的待處理例外，先清除
        unsafe { fnclex() };
        // 0x027F: extended precision, round-to-nearest, all exceptions masked
        unsafe { fldcw(0x027F) };

        let saved_mxcsr = unsafe { stmxcsr() };
        unsafe { ldmxcsr(MXCSR_RUST_DEFAULT) };
        FpGuard {
            saved_cw,
            saved_mxcsr,
        }
    }
}

#[cfg(target_arch = "x86")]
impl Drop for FpGuard {
    #[inline]
    fn drop(&mut self) {
        unsafe {
            // 還原成宿主的控制字前先清除旗標，避免我們運算留下的旗標
            // 在宿主解除遮罩的例外下被觸發
            fnclex();
            fldcw(self.saved_cw);
            ldmxcsr(self.saved_mxcsr);
        }
    }
}

#[cfg(not(any(target_arch = "x86_64", target_arch = "x86")))]
pub(crate) struct FpGuard;

#[cfg(not(any(target_arch = "x86_64", target_arch = "x86")))]
impl FpGuard {
    pub fn enter() -> Self {
        FpGuard
    }
}

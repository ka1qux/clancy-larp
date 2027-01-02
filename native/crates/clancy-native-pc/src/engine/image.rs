//! Reading and comparing the program's bytes before anything of it is changed.
use std::ffi::c_void;

use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// How much memory the program takes, by its header.
pub(super) const BYTES: usize = 0x0B06_D000;

/// Fills `bytes` with what is at `address`; false where that is not all there.
pub(super) fn read(address: usize, bytes: &mut [u8]) -> bool {
    if address == 0 || address.checked_add(bytes.len()).is_none() {
        return false;
    }
    let mut copied = 0;
    // SAFETY: Windows looks whether the source is there, and `bytes` has room for as much.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), address as *const c_void, bytes.as_mut_ptr().cast(), bytes.len(), &mut copied) };
    ok != 0 && copied == bytes.len()
}

pub(super) fn matches(base: usize, rva: usize, expected: &[u8]) -> bool {
    let Some(at) = base.checked_add(rva) else { return false };
    let mut there = vec![0; expected.len()];
    base != 0 && !expected.is_empty() && read(at, &mut there) && there == expected
}

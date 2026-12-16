use crate::event::{win32, ShellError};
use crate::window::Window;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber,
    IsClipboardFormatAvailable, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::System::Ole::CF_UNICODETEXT;

struct Open;

impl Open {
    fn acquire(owner: Option<HWND>) -> Result<Open, ShellError> {
        (0..5)
            .find_map(|attempt| {
                unsafe { OpenClipboard(owner) }
                    .is_ok()
                    .then(|| Open)
                    .or_else(|| {
                        std::thread::sleep(std::time::Duration::from_millis(2 << attempt));
                        None
                    })
            })
            .ok_or(ShellError::ClipboardBusy)
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        let _ = unsafe { CloseClipboard() };
    }
}

struct LockedGlobal {
    handle: HGLOBAL,
    ptr: *const u8,
}

impl LockedGlobal {
    unsafe fn lock(handle: HGLOBAL) -> Result<Self, ShellError> {
        let ptr = unsafe { GlobalLock(handle) } as *const u8;
        if ptr.is_null() {
            return Err(ShellError::ClipboardUnavailable);
        }
        Ok(Self { handle, ptr })
    }
}

impl Drop for LockedGlobal {
    fn drop(&mut self) {
        let _ = unsafe { GlobalUnlock(self.handle) };
    }
}

fn decode_utf16_units(units: &[u16]) -> String {
    let len = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    String::from_utf16_lossy(&units[..len])
}

fn decode_utf16_bytes(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .copied()
        .map(u16::from_ne_bytes)
        .take_while(|&u| u != 0)
        .collect();
    String::from_utf16_lossy(&units)
}

pub fn is_empty() -> bool {
    unsafe { windows::Win32::System::DataExchange::CountClipboardFormats() == 0 }
}

pub fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

pub fn get_text() -> Result<Option<String>, ShellError> {
    let _open = Open::acquire(None)?;
    unsafe {
        if IsClipboardFormatAvailable(u32::from(CF_UNICODETEXT.0)).is_err() {
            return Ok(None);
        }
        let data = GetClipboardData(u32::from(CF_UNICODETEXT.0))
            .map_err(|e| win32("GetClipboardData", e))?;
        let global = HGLOBAL(data.0);
        let locked = LockedGlobal::lock(global)?;
        let byte_len = GlobalSize(global);
        let max_units = byte_len / std::mem::size_of::<u16>();
        if max_units == 0 {
            return Ok(Some(String::new()));
        }
        let ptr = locked.ptr as *const u16;
        let text = if ptr.is_aligned() {
            let units = std::slice::from_raw_parts(ptr, max_units);
            decode_utf16_units(units)
        } else {
            let bytes =
                std::slice::from_raw_parts(locked.ptr, max_units * std::mem::size_of::<u16>());
            decode_utf16_bytes(bytes)
        };
        Ok(Some(text))
    }
}

pub fn set_text(owner: Window, text: &str) -> Result<(), ShellError> {
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = units.len() * std::mem::size_of::<u16>();
    let _open = Open::acquire(Some(crate::wndproc::hwnd_from(owner.hwnd)))?;
    unsafe {
        EmptyClipboard().map_err(|e| win32("EmptyClipboard", e))?;
        let global = GlobalAlloc(GMEM_MOVEABLE, bytes).map_err(|e| win32("GlobalAlloc", e))?;
        let ptr = GlobalLock(global) as *mut u16;
        if ptr.is_null() {
            let _ = GlobalFree(Some(global));
            return Err(ShellError::ClipboardUnavailable);
        }
        std::ptr::copy_nonoverlapping(units.as_ptr(), ptr, units.len());
        let _ = GlobalUnlock(global);
        match SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(global.0))) {
            Ok(_) => Ok(()),
            Err(e) => {
                let _ = GlobalFree(Some(global));
                Err(win32("SetClipboardData", e))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{decode_utf16_bytes, decode_utf16_units};

    #[test]
    fn decode_utf16_units_handles_nul_and_unterminated() {
        assert_eq!(decode_utf16_units(&[]), "");
        assert_eq!(decode_utf16_units(&[0]), "");
        assert_eq!(decode_utf16_units(&[0x0041, 0x0042, 0]), "AB");
        assert_eq!(decode_utf16_units(&[0x0041, 0x0042]), "AB");
        assert_eq!(decode_utf16_units(&[0x0041, 0, 0x0042]), "A");
    }

    #[test]
    fn decode_utf16_bytes_handles_odd_length_and_unterminated() {
        assert_eq!(decode_utf16_bytes(&[]), "");
        assert_eq!(decode_utf16_bytes(&[0x41]), "");
        assert_eq!(decode_utf16_bytes(&[0x00, 0x00]), "");
        assert_eq!(decode_utf16_bytes(&[0x41, 0x00, 0x42, 0x00]), "AB");
        assert_eq!(decode_utf16_bytes(&[0x41, 0x00, 0x42, 0x00, 0x43]), "AB");
        assert_eq!(
            decode_utf16_bytes(&[0x41, 0x00, 0x00, 0x00, 0x42, 0x00]),
            "A"
        );
    }
}

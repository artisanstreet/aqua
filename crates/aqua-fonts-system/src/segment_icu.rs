use std::ffi::{c_char, c_int, c_void};

const UBRK_WORD: c_int = 1;
const UBRK_LINE: c_int = 2;
const UBRK_DONE: i32 = -1;

#[cfg_attr(target_vendor = "apple", link(name = "icucore"))]
#[cfg_attr(windows, link(name = "icu"))]
unsafe extern "C" {
    fn ubrk_open(
        kind: c_int,
        locale: *const c_char,
        text: *const u16,
        text_length: i32,
        status: *mut i32,
    ) -> *mut c_void;
    fn ubrk_first(bi: *mut c_void) -> i32;
    fn ubrk_next(bi: *mut c_void) -> i32;
    fn ubrk_close(bi: *mut c_void);
}

fn segment(text: &str, kind: c_int, offset: usize) -> Vec<usize> {
    if text.is_empty() {
        return vec![offset];
    }
    let mut utf16 = Vec::with_capacity(text.len());
    let mut utf8_at_utf16 = Vec::with_capacity(text.len() + 1);
    for (byte_offset, ch) in text.char_indices() {
        let mut buf = [0u16; 2];
        let encoded = ch.encode_utf16(&mut buf);
        for &unit in encoded.iter() {
            utf16.push(unit);
            utf8_at_utf16.push(byte_offset);
        }
    }
    utf8_at_utf16.push(text.len());
    let utf16_len = utf16.len();
    let mut breaks = Vec::new();
    let mut status: i32 = 0;
    unsafe {
        let bi = ubrk_open(
            kind,
            c"".as_ptr(),
            utf16.as_ptr(),
            utf16_len as i32,
            &mut status,
        );
        if !bi.is_null() && status <= 0 {
            let mut pos = ubrk_first(bi);
            while pos != UBRK_DONE {
                let idx = (pos as usize).min(utf16_len);
                breaks.push(utf8_at_utf16[idx] + offset);
                pos = ubrk_next(bi);
            }
            ubrk_close(bi);
        } else {
            if !bi.is_null() {
                ubrk_close(bi);
            }
            breaks.push(offset);
            breaks.push(text.len() + offset);
        }
    }
    breaks.sort_unstable();
    breaks.dedup();
    breaks
}

pub fn line_breaks(text: &str, offset: usize) -> Vec<usize> {
    segment(text, UBRK_LINE, offset)
}

pub fn word_breaks(text: &str) -> Vec<usize> {
    segment(text, UBRK_WORD, 0)
}

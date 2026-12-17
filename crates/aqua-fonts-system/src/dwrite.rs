use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::core::{Interface, PCWSTR};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection, IDWriteFontFile,
    IDWriteLocalFontFileLoader, DWRITE_FACTORY_TYPE_SHARED,
};

use crate::Generic;

pub(crate) fn generic_lead_families(generic: Generic) -> &'static [&'static str] {
    match generic {
        Generic::SansSerif => &["Segoe UI", "Arial"],
        Generic::Serif => &["Times New Roman", "Georgia"],
        Generic::Monospace => &["Cascadia Mono", "Consolas"],
        Generic::Cursive => &["Segoe Script", "Comic Sans MS"],
        Generic::Fantasy => &["Impact"],
        Generic::Emoji => &["Segoe UI Emoji"],
    }
}

pub(crate) fn family_files(family: &str) -> Vec<PathBuf> {
    let Ok(factory) =
        (unsafe { DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) })
    else {
        return Vec::new();
    };
    let mut collection: Option<IDWriteFontCollection> = None;
    if unsafe { factory.GetSystemFontCollection(&mut collection, false) }.is_err() {
        return Vec::new();
    }
    let Some(collection) = collection else {
        return Vec::new();
    };
    let wide: Vec<u16> = family.encode_utf16().chain(std::iter::once(0)).collect();
    let mut index = 0u32;
    let mut exists = windows::core::BOOL(0);
    if unsafe { collection.FindFamilyName(PCWSTR(wide.as_ptr()), &mut index, &mut exists) }.is_err()
        || !exists.as_bool()
    {
        return Vec::new();
    }
    let Ok(font_family) = (unsafe { collection.GetFontFamily(index) }) else {
        return Vec::new();
    };
    let count = unsafe { font_family.GetFontCount() };
    let mut paths = Vec::new();
    for i in 0..count {
        let Ok(font) = (unsafe { font_family.GetFont(i) }) else {
            continue;
        };
        let Ok(face) = (unsafe { font.CreateFontFace() }) else {
            continue;
        };
        let mut file_count = 0u32;
        if unsafe { face.GetFiles(&mut file_count, None) }.is_err() || file_count == 0 {
            continue;
        }
        let mut files: Vec<Option<IDWriteFontFile>> = vec![None; file_count as usize];
        if unsafe { face.GetFiles(&mut file_count, Some(files.as_mut_ptr())) }.is_err() {
            continue;
        }
        for file in files.into_iter().flatten() {
            let Ok(loader) = (unsafe { file.GetLoader() }) else {
                continue;
            };
            let Ok(local) = loader.cast::<IDWriteLocalFontFileLoader>() else {
                continue;
            };
            let mut key_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
            let mut key_size = 0u32;
            if unsafe { file.GetReferenceKey(&mut key_ptr, &mut key_size) }.is_err()
                || key_ptr.is_null()
            {
                continue;
            }
            let Ok(path_len) = (unsafe { local.GetFilePathLengthFromKey(key_ptr, key_size) })
            else {
                continue;
            };
            let mut buf = vec![0u16; (path_len as usize) + 1];
            if unsafe { local.GetFilePathFromKey(key_ptr, key_size, &mut buf) }.is_ok() {
                let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                let path = PathBuf::from(OsString::from_wide(&buf[..len]));
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
    }
    paths
}

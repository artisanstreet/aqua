use crate::drag_out::content::{file_list, DragContent, DragContentError, DragImage};
use crate::state;
use crate::window::wide;
use crate::wndproc::{hwnd_from, MODAL_TIMER};
use aqua_protocol::WindowId;
use std::os::windows::ffi::OsStrExt;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{GlobalFree, E_OUTOFMEMORY, HWND};
use windows::Win32::System::Com::{
    IDataObject, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::{
    IDropSource, OleInitialize, CF_DIB, CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY, DROPEFFECT_LINK,
    DROPEFFECT_NONE,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, ReleaseCapture, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::Shell::{
    SHCreateDataObject, SHDoDragDrop, CFSTR_FILECONTENTS, CFSTR_FILEDESCRIPTORW, FD_FILESIZE,
    FD_UNICODE, FILEDESCRIPTORW, FILEGROUPDESCRIPTORW,
};
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};

pub type DragHandler = Box<dyn FnOnce(Result<DragOutcome, DragError>)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DragOutcome {
    Copied,
    Linked,
    Cancelled,
}

#[derive(Debug, thiserror::Error)]
pub enum DragError {
    #[error("the dragged content cannot be offered to other programs")]
    Content(#[from] DragContentError),
    #[error("{call} failed while dragging out of a window")]
    Native {
        call: &'static str,
        #[source]
        source: windows::core::Error,
    },
}

pub(crate) struct Pending {
    hwnd: isize,
    content: DragContent,
    on_done: DragHandler,
}

fn native(call: &'static str) -> impl FnOnce(windows::core::Error) -> DragError {
    move |source| DragError::Native { call, source }
}

fn global(bytes: &[u8]) -> windows::core::Result<STGMEDIUM> {
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }?;
    let target = unsafe { GlobalLock(memory) };
    if target.is_null() {
        let _ = unsafe { GlobalFree(Some(memory)) };
        return Err(E_OUTOFMEMORY.into());
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), target.cast::<u8>(), bytes.len());
        let _ = GlobalUnlock(memory);
    }
    Ok(STGMEDIUM {
        tymed: TYMED_HGLOBAL.0 as u32,
        u: STGMEDIUM_0 { hGlobal: memory },
        pUnkForRelease: std::mem::ManuallyDrop::new(None),
    })
}

fn offer(object: &IDataObject, format: u16, index: i32, bytes: &[u8]) -> Result<(), DragError> {
    let format = FORMATETC {
        cfFormat: format,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: index,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    let medium = global(bytes).map_err(native("GlobalAlloc"))?;
    unsafe { object.SetData(&format, &medium, true) }.map_err(|source| {
        let _ = unsafe { GlobalFree(Some(medium.u.hGlobal)) };
        DragError::Native {
            call: "IDataObject::SetData",
            source,
        }
    })
}

fn registered(name: PCWSTR) -> u16 {
    unsafe { RegisterClipboardFormatW(name) as u16 }
}

fn file_descriptor(name: &str, size: usize) -> Vec<u8> {
    let mut file = FILEDESCRIPTORW {
        dwFlags: (FD_FILESIZE.0 | FD_UNICODE.0) as u32,
        nFileSizeLow: size as u32,
        ..Default::default()
    };
    let mut file_name = [0u16; 260];
    file_name
        .iter_mut()
        .zip(name.encode_utf16().take(259))
        .for_each(|(slot, unit)| *slot = unit);
    file.cFileName = file_name;
    let group = FILEGROUPDESCRIPTORW {
        cItems: 1,
        fgd: [file],
    };
    unsafe {
        std::slice::from_raw_parts(
            (&group as *const FILEGROUPDESCRIPTORW).cast::<u8>(),
            std::mem::size_of::<FILEGROUPDESCRIPTORW>(),
        )
    }
    .to_vec()
}

fn offer_image(object: &IDataObject, image: &DragImage) -> Result<(), DragError> {
    let png = image.png()?;
    let descriptor = file_descriptor(image.file_name(), png.len());
    offer(object, registered(w!("PNG")), -1, &png)?;
    offer(object, CF_DIB.0, -1, &image.bitmap_over_white()?)?;
    offer(object, registered(CFSTR_FILEDESCRIPTORW), -1, &descriptor)?;
    offer(object, registered(CFSTR_FILECONTENTS), 0, &png)
}

pub fn data_object(content: &DragContent) -> Result<IDataObject, DragError> {
    let object: IDataObject =
        unsafe { SHCreateDataObject(None, None, None) }.map_err(native("SHCreateDataObject"))?;
    match content {
        DragContent::Files(paths) => {
            let names = paths
                .iter()
                .map(|path| path.as_os_str().encode_wide().collect());
            offer(&object, CF_HDROP.0, -1, &file_list(names))?;
        }
        DragContent::Text(text) => {
            let units: Vec<u8> = wide(text).into_iter().flat_map(u16::to_le_bytes).collect();
            offer(&object, CF_UNICODETEXT.0, -1, &units)?;
        }
        DragContent::Image(image) => offer_image(&object, image)?,
    }
    Ok(object)
}

pub fn start(window: WindowId, content: DragContent, on_done: DragHandler) {
    let hwnd = window.raw() as isize;
    state::with(|s| {
        s.drags.push_back(Pending {
            hwnd,
            content,
            on_done,
        })
    });
    crate::looping::post_wake(hwnd);
}

fn button_held() -> bool {
    [VK_LBUTTON, VK_RBUTTON]
        .into_iter()
        .any(|button| unsafe { GetAsyncKeyState(i32::from(button.0)) } < 0)
}

fn drag(hwnd: HWND, content: &DragContent) -> Result<DragOutcome, DragError> {
    if !button_held() {
        return Ok(DragOutcome::Cancelled);
    }
    unsafe { OleInitialize(None) }.map_err(native("OleInitialize"))?;
    let object = data_object(content)?;
    let _ = unsafe { ReleaseCapture() };
    state::with(|s| s.in_modal = true);
    unsafe { SetTimer(Some(hwnd), MODAL_TIMER, 10, None) };
    let effect = unsafe {
        SHDoDragDrop(
            Some(hwnd),
            &object,
            None::<&IDropSource>,
            DROPEFFECT_COPY | DROPEFFECT_LINK,
        )
    };
    let _ = unsafe { KillTimer(Some(hwnd), MODAL_TIMER) };
    state::with(|s| s.in_modal = false);
    match effect.map_err(native("SHDoDragDrop"))? {
        DROPEFFECT_NONE => Ok(DragOutcome::Cancelled),
        DROPEFFECT_LINK => Ok(DragOutcome::Linked),
        _ => Ok(DragOutcome::Copied),
    }
}

pub(crate) fn run_pending() {
    while let Some(pending) = state::with(|s| s.drags.pop_front()) {
        let outcome = drag(hwnd_from(pending.hwnd), &pending.content);
        (pending.on_done)(outcome);
    }
}

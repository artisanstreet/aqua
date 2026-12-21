use crate::event::ShellEvent;
use crate::instance::{SecondLaunch, MAX_LAUNCH_UNITS};
use crate::window::wide;
use aqua_protocol::WindowId;
use aqua_shell::AppId;
use std::ffi::OsString;
use std::os::windows::ffi::OsStrExt;
use std::rc::Rc;
use windows::core::{Owned, PCWSTR};
use windows::Win32::Foundation::{
    GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WPARAM,
};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, SetEvent, WaitForSingleObject,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW,
    GetWindowLongPtrW, GetWindowThreadProcessId, RegisterClassW, SendMessageTimeoutW,
    SetWindowLongPtrW, GWLP_USERDATA, HWND_MESSAGE, SMTO_ABORTIFHUNG, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_COPYDATA, WNDCLASSW,
};

const CLASS: &str = "AquaInstance";
const LAUNCH: usize = 0x4151_4C4E;
const READY_MS: u32 = 5_000;
const DELIVERY_MS: u32 = 10_000;

pub type LaunchHandler = Box<dyn Fn(SecondLaunch)>;

#[derive(Debug, thiserror::Error)]
pub enum ClaimError {
    #[error("{call} failed while claiming {app_id}")]
    Native {
        app_id: String,
        call: &'static str,
        #[source]
        source: windows::core::Error,
    },
    #[error("the working directory of this launch of {app_id} is unknown")]
    WorkingDirectory {
        app_id: String,
        #[source]
        source: std::io::Error,
    },
    #[error("the arguments of this launch of {app_id} are too long to forward")]
    ArgumentsTooLong { app_id: String },
    #[error("the running {app_id} is still starting and takes no launches yet")]
    NotReady { app_id: String },
    #[error("the running {app_id} did not accept this launch")]
    Rejected { app_id: String },
}

pub enum Claim {
    First(FirstInstance),
    Done,
}

pub struct FirstInstance {
    receiver: HWND,
    handler: *const LaunchHandler,
    _ready: Owned<HANDLE>,
    _claim: Owned<HANDLE>,
}

impl Drop for FirstInstance {
    fn drop(&mut self) {
        unsafe { SetWindowLongPtrW(self.receiver, GWLP_USERDATA, 0) };
        if let Err(error) = unsafe { DestroyWindow(self.receiver) } {
            eprintln!("aqua: the launch receiver could not be closed: {error}");
        }
        drop(unsafe { Rc::from_raw(self.handler) });
    }
}

unsafe fn read_launch(data: *const COPYDATASTRUCT) -> Option<SecondLaunch> {
    let data = unsafe { data.as_ref() }?;
    let sound = data.dwData == LAUNCH
        && !data.lpData.is_null()
        && data.cbData % 2 == 0
        && (data.cbData as usize / 2) <= MAX_LAUNCH_UNITS;
    sound.then_some(())?;
    let bytes =
        unsafe { std::slice::from_raw_parts(data.lpData.cast::<u8>(), data.cbData as usize) };
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| u16::from_ne_bytes(*pair))
        .collect();
    SecondLaunch::decode(&units)
}

unsafe extern "system" fn receive(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message != WM_COPYDATA {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let handler = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const LaunchHandler;
    if handler.is_null() {
        return LRESULT(0);
    }
    let Some(launch) = (unsafe { read_launch(lparam.0 as *const COPYDATASTRUCT) }) else {
        return LRESULT(0);
    };
    let handler = unsafe {
        Rc::increment_strong_count(handler);
        Rc::from_raw(handler)
    };
    handler(launch);
    LRESULT(1)
}

fn create_receiver(app_id: &AppId) -> windows::core::Result<HWND> {
    let instance = unsafe { GetModuleHandleW(None) }?;
    let class = wide(CLASS);
    let description = WNDCLASSW {
        lpfnWndProc: Some(receive),
        hInstance: instance.into(),
        lpszClassName: PCWSTR(class.as_ptr()),
        ..Default::default()
    };
    unsafe { RegisterClassW(&description) };
    let title = wide(app_id.as_str());
    unsafe {
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(instance.into()),
            None,
        )
    }
}

fn forward(app_id: &AppId, launch: &SecondLaunch) -> Result<(), ClaimError> {
    let name = || app_id.as_str().to_owned();
    let units = launch
        .encode()
        .ok_or_else(|| ClaimError::ArgumentsTooLong { app_id: name() })?;
    let class = wide(CLASS);
    let title = wide(app_id.as_str());
    let receiver = unsafe {
        FindWindowExW(
            Some(HWND_MESSAGE),
            None,
            PCWSTR(class.as_ptr()),
            PCWSTR(title.as_ptr()),
        )
    }
    .map_err(|source| ClaimError::Native {
        app_id: name(),
        call: "FindWindowExW",
        source,
    })?;
    let mut process = 0u32;
    unsafe { GetWindowThreadProcessId(receiver, Some(&mut process)) };
    let _ = unsafe { AllowSetForegroundWindow(process) };
    let payload = COPYDATASTRUCT {
        dwData: LAUNCH,
        cbData: (units.len() * 2) as u32,
        lpData: units.as_ptr() as *mut _,
    };
    let mut accepted = 0usize;
    let delivered = unsafe {
        SendMessageTimeoutW(
            receiver,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM(&payload as *const COPYDATASTRUCT as isize),
            SMTO_ABORTIFHUNG,
            DELIVERY_MS,
            Some(&mut accepted),
        )
    };
    match delivered.0 != 0 && accepted == 1 {
        true => Ok(()),
        false => Err(ClaimError::Rejected { app_id: name() }),
    }
}

pub fn claim(
    app_id: &AppId,
    arguments: impl IntoIterator<Item = OsString>,
    on_launch: LaunchHandler,
) -> Result<Claim, ClaimError> {
    if crate::dialogs::run_helper_if_requested() {
        return Ok(Claim::Done);
    }
    let name = || app_id.as_str().to_owned();
    let native = |call| {
        move |source| ClaimError::Native {
            app_id: name(),
            call,
            source,
        }
    };
    let mutex_name = wide(&format!(r"Local\{}.instance", app_id.as_str()));
    let event_name = wide(&format!(r"Local\{}.ready", app_id.as_str()));
    let mutex = unsafe { CreateMutexW(None, false, PCWSTR(mutex_name.as_ptr())) }
        .map_err(native("CreateMutexW"))?;
    let running = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let claim = unsafe { Owned::new(mutex) };
    let event = unsafe { CreateEventW(None, true, false, PCWSTR(event_name.as_ptr())) }
        .map_err(native("CreateEventW"))?;
    let ready = unsafe { Owned::new(event) };
    if running {
        let working_directory =
            std::env::current_dir().map_err(|source| ClaimError::WorkingDirectory {
                app_id: name(),
                source,
            })?;
        let launch = SecondLaunch::from_units(
            working_directory.as_os_str().encode_wide().collect(),
            arguments
                .into_iter()
                .map(|argument| argument.encode_wide().collect()),
        );
        return match unsafe { WaitForSingleObject(*ready, READY_MS) } {
            WAIT_OBJECT_0 => forward(app_id, &launch).map(|()| Claim::Done),
            _ => Err(ClaimError::NotReady { app_id: name() }),
        };
    }
    let receiver = create_receiver(app_id).map_err(native("CreateWindowExW"))?;
    let handler = Rc::into_raw(Rc::new(on_launch));
    unsafe { SetWindowLongPtrW(receiver, GWLP_USERDATA, handler as isize) };
    let first = FirstInstance {
        receiver,
        handler,
        _ready: ready,
        _claim: claim,
    };
    unsafe { SetEvent(*first._ready) }.map_err(native("SetEvent"))?;
    Ok(Claim::First(first))
}

pub fn open_url(window: WindowId, url: String) {
    let raw = window.raw() as isize;
    crate::state::emit(raw, ShellEvent::OpenUrl(url));
    crate::looping::post_wake(raw);
}

#![allow(dead_code, unsafe_code)]

use std::ffi::c_void;

const WTS_CURRENT_SESSION: u32 = u32::MAX;
const WTS_SESSION_INFO_EX: i32 = 25;
const SESSION_STATE_OFFSET: usize = 12;
const SESSION_FLAGS_OFFSET: usize = 16;
const SESSION_ACTIVE: i32 = 0;
const SESSION_UNLOCKED: i32 = 1;

#[link(name = "wtsapi32")]
unsafe extern "system" {
    fn WTSQuerySessionInformationW(
        server: *mut c_void,
        session: u32,
        class: i32,
        buffer: *mut *mut u8,
        length: *mut u32,
    ) -> i32;
    fn WTSFreeMemory(memory: *mut c_void);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Desktop {
    Shown,
    Locked,
    Disconnected,
}

pub fn desktop() -> Desktop {
    let mut buffer: *mut u8 = std::ptr::null_mut();
    let mut length = 0u32;
    let queried = unsafe {
        WTSQuerySessionInformationW(
            std::ptr::null_mut(),
            WTS_CURRENT_SESSION,
            WTS_SESSION_INFO_EX,
            &mut buffer,
            &mut length,
        )
    } != 0;
    match queried && !buffer.is_null() && length as usize >= SESSION_FLAGS_OFFSET + 4 {
        true => {
            let read = |offset: usize| unsafe { buffer.add(offset).cast::<i32>().read_unaligned() };
            let (state, flags) = (read(SESSION_STATE_OFFSET), read(SESSION_FLAGS_OFFSET));
            unsafe { WTSFreeMemory(buffer.cast()) };
            match (state == SESSION_ACTIVE, flags == SESSION_UNLOCKED) {
                (false, _) => Desktop::Disconnected,
                (true, false) => Desktop::Locked,
                (true, true) => Desktop::Shown,
            }
        }
        false => Desktop::Shown,
    }
}

fn require_shown(test: &str, consequence: &str) -> bool {
    match desktop() {
        Desktop::Shown => true,
        Desktop::Locked => {
            eprintln!("SKIP-SESSION-LOCKED {test}: the user session is locked, so {consequence}");
            false
        }
        Desktop::Disconnected => {
            eprintln!(
                "SKIP-SESSION-DISCONNECTED {test}: the session is disconnected and DWM composes nothing for it, so {consequence}"
            );
            false
        }
    }
}

pub fn require(test: &str) -> bool {
    require_shown(test, "desktop capture reads black")
}

pub fn require_presents(test: &str) -> bool {
    require_shown(test, "DXGI reports every present occluded")
}

use std::collections::VecDeque;
use std::time::Duration;

use windows::core::Interface;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D11::ID3D11Device;
use windows::Win32::Graphics::Dxgi::IDXGIDevice2;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use crate::hal::{Core, Error};

pub const MAX_FRAMES_IN_FLIGHT: usize = 2;
const DEVICE_CHECK_INTERVAL: Duration = Duration::from_millis(250);

struct Completion(HANDLE);

impl Completion {
    fn new() -> Result<Self, Error> {
        Ok(Self(unsafe { CreateEventW(None, false, false, None)? }))
    }

    fn wait(&self, timeout: Duration) -> bool {
        unsafe { WaitForSingleObject(self.0, timeout.as_millis() as u32) == WAIT_OBJECT_0 }
    }
}

impl Drop for Completion {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) }.expect("invariant: a frame completion owns its event");
    }
}

#[derive(Default)]
pub struct FrameQueue {
    drawing: VecDeque<Completion>,
    spare: Vec<Completion>,
}

impl FrameQueue {
    pub fn submitted(&mut self, device: &ID3D11Device) -> Result<(), Error> {
        let completion = match self.spare.pop() {
            Some(completion) => completion,
            None => Completion::new()?,
        };
        unsafe {
            device
                .cast::<IDXGIDevice2>()?
                .EnqueueSetEvent(completion.0)?
        };
        self.drawing.push_back(completion);
        Ok(())
    }

    pub fn in_flight(&mut self) -> usize {
        while self.retire_oldest(Duration::ZERO) {}
        self.drawing.len()
    }

    pub fn wait_for_room(&mut self, core: &Core) -> Result<(), Error> {
        while self.in_flight() >= MAX_FRAMES_IN_FLIGHT {
            if !self.retire_oldest(DEVICE_CHECK_INTERVAL) {
                core.check_removed()?;
            }
        }
        Ok(())
    }

    fn retire_oldest(&mut self, timeout: Duration) -> bool {
        let finished = self
            .drawing
            .front()
            .is_some_and(|oldest| oldest.wait(timeout));
        if finished {
            self.spare.extend(self.drawing.pop_front());
        }
        finished
    }
}

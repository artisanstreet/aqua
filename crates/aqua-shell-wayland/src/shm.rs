use crate::lease::{LeaseEvents, SurfaceCore};
use crate::state::Shell;
use aqua_protocol::WindowId;
use aqua_shell::ShellError;
use rustix::fs::{memfd_create, MemfdFlags};
use std::fs::File;
use std::os::fd::AsFd;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicBool, Ordering};
use wayland_client::protocol::wl_buffer::{self, WlBuffer};
use wayland_client::protocol::wl_shm::Format;
use wayland_client::protocol::wl_shm_pool::WlShmPool;
use wayland_client::{delegate_noop, Connection, Dispatch, Proxy, QueueHandle};

struct Layout {
    width: i32,
    height: i32,
    stride: i32,
    length: i32,
}

impl Layout {
    fn new((width, height): (u32, u32)) -> Option<Self> {
        let width = i32::try_from(width).ok()?;
        let height = i32::try_from(height).ok()?;
        let stride = width.checked_mul(4)?;
        let length = stride.checked_mul(height)?;
        (length > 0).then_some(Self {
            width,
            height,
            stride,
            length,
        })
    }
}

fn error(reason: impl ToString) -> ShellError {
    ShellError::Wayland("wl_shm", reason.to_string())
}

fn create<D, U>(
    core: &SurfaceCore,
    qh: &QueueHandle<D>,
    layout: &Layout,
    data: U,
) -> Result<(File, WlBuffer), ShellError>
where
    D: Dispatch<WlShmPool, ()> + Dispatch<WlBuffer, U> + 'static,
    U: Send + Sync + 'static,
{
    let shm = core.shm.as_ref().ok_or_else(|| error("unavailable"))?;
    let file = File::from(memfd_create("aqua-present", MemfdFlags::CLOEXEC).map_err(error)?);
    file.set_len(layout.length as u64).map_err(error)?;
    let format = match core.alpha_surface {
        true => Format::Argb8888,
        false => Format::Xrgb8888,
    };
    let pool = shm.create_pool(file.as_fd(), layout.length, qh, ());
    let buffer = pool.create_buffer(
        0,
        layout.width,
        layout.height,
        layout.stride,
        format,
        qh,
        data,
    );
    pool.destroy();
    Ok((file, buffer))
}

struct Slot {
    file: File,
    buffer: WlBuffer,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

#[derive(Default)]
pub(crate) struct Buffers {
    size: (u32, u32),
    slots: Vec<Slot>,
}

impl Buffers {
    pub(crate) fn attach(
        &mut self,
        core: &SurfaceCore,
        qh: &QueueHandle<LeaseEvents>,
        size: (u32, u32),
        pixels: &[u8],
    ) -> Result<(), ShellError> {
        let layout = Layout::new(size)
            .filter(|layout| layout.length as usize == pixels.len())
            .ok_or_else(|| error("invalid BGRA buffer size"))?;
        if self.size != size {
            self.slots.clear();
            self.size = size;
        }
        let available = self.slots.iter().find(|slot| {
            slot.buffer
                .data::<AtomicBool>()
                .is_some_and(|busy| !busy.load(Ordering::Acquire))
        });
        let slot = match available {
            Some(slot) => slot,
            None => {
                if self.slots.len() == 3 {
                    self.slots.remove(0);
                }
                let (file, buffer) = create(core, qh, &layout, AtomicBool::new(false))?;
                self.slots.push_mut(Slot { file, buffer })
            }
        };
        slot.file.write_all_at(pixels, 0).map_err(error)?;
        slot.buffer
            .data::<AtomicBool>()
            .ok_or_else(|| error("missing buffer release state"))?
            .store(true, Ordering::Release);
        core.surface.attach(Some(&slot.buffer), 0, 0);
        Ok(())
    }
}

pub(crate) fn present(
    shell: &mut Shell,
    id: WindowId,
    width: u32,
    height: u32,
    pixels: &[u8],
) -> bool {
    let Some(layout) =
        Layout::new((width, height)).filter(|layout| layout.length as usize <= pixels.len())
    else {
        return false;
    };
    let Some(window) = shell.windows.get(&id) else {
        return false;
    };
    let Ok((file, buffer)) = create(&window.core, &shell.qh, &layout, ()) else {
        return false;
    };
    if file
        .write_all_at(&pixels[..layout.length as usize], 0)
        .is_err()
    {
        buffer.destroy();
        return false;
    }
    let surface = &window.core.surface;
    surface.attach(Some(&buffer), 0, 0);
    window.core.apply_geometry((width, height));
    surface.damage_buffer(0, 0, layout.width, layout.height);
    surface.commit();
    true
}

impl Dispatch<WlBuffer, AtomicBool> for LeaseEvents {
    fn event(
        _: &mut Self,
        _: &WlBuffer,
        event: wl_buffer::Event,
        busy: &AtomicBool,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            busy.store(false, Ordering::Release);
        }
    }
}

impl Dispatch<WlBuffer, ()> for Shell {
    fn event(
        _: &mut Self,
        buffer: &WlBuffer,
        event: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_buffer::Event::Release = event {
            buffer.destroy();
        }
    }
}

delegate_noop!(Shell: WlShmPool);
delegate_noop!(LeaseEvents: WlShmPool);

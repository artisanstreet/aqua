use aqua_graph::Extent;
use aqua_protocol::{GpuError, SurfaceId, SurfacePixels};

use crate::image::{copy, size};
use crate::link::Operation;
use crate::surface::{Retained, Unpresented};
use crate::WebGpu;

const ROW_ALIGNMENT: u32 = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;

#[derive(Clone, Copy)]
enum Order {
    Rgba,
    Bgra,
}

impl Order {
    fn of(format: wgpu::TextureFormat) -> Result<Self, GpuError> {
        match format {
            wgpu::TextureFormat::Rgba8Unorm => Ok(Self::Rgba),
            wgpu::TextureFormat::Bgra8Unorm => Ok(Self::Bgra),
            _ => Err(GpuError::Unsupported(
                "WebGPU readback of a surface that is not 8-bit RGBA or BGRA",
            )),
        }
    }

    fn rgba8(self, [first, green, third, alpha]: [u8; 4]) -> [u8; 4] {
        match self {
            Self::Rgba => [first, green, third, alpha],
            Self::Bgra => [third, green, first, alpha],
        }
    }
}

impl WebGpu {
    pub async fn read_pixels(&mut self, surface: SurfaceId) -> Result<SurfacePixels, GpuError> {
        self.healthy()?;
        let entry = self
            .surfaces
            .get(&surface)
            .ok_or(GpuError::UnknownSurface(surface))?;
        let shown = self.canvas_id == Some(surface);
        let texture = match (shown, &self.unpresented, entry.retained) {
            (true, Unpresented::InCanvas(frame), _)
                if frame
                    .texture
                    .usage()
                    .contains(wgpu::TextureUsages::COPY_SRC) =>
            {
                frame.texture.clone()
            }
            (true, Unpresented::Nothing, Retained::Stale) => {
                return Err(GpuError::Unsupported(
                    "reading back a canvas frame after it was presented straight to the canvas",
                ));
            }
            _ => entry.image.texture.clone(),
        };
        let order = Order::of(texture.format())?;
        let extent = entry.image.extent;
        let row = (extent.width * 4).next_multiple_of(ROW_ALIGNMENT);
        let scope = self.shared.scope(&self.device);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Aqua WebGPU readback"),
            size: u64::from(row) * u64::from(extent.height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            copy(&texture, [0, 0]),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(extent.height),
                },
            },
            size(extent),
        );
        self.queue.submit([encoder.finish()]);
        self.shared.close(scope, Operation::Readback(surface));
        let (sender, receiver) = async_channel::bounded(1);
        buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |mapped| {
                match sender.try_send(mapped) {
                    Ok(()) | Err(async_channel::TrySendError::Closed(_)) => {}
                    Err(async_channel::TrySendError::Full(_)) => {
                        unreachable!("a readback channel carries its only mapping")
                    }
                }
            });
        self.drive_callbacks();
        receiver
            .recv()
            .await
            .expect("invariant: wgpu settles every buffer mapping it accepts")
            .map_err(|error| {
                GpuError::DeviceFailure(format!(
                    "map WebGPU readback of surface {}: {error}",
                    surface.0
                ))
            })?;
        let rgba8 = unpack(&buffer.slice(..).get_mapped_range(), extent, row, order);
        buffer.unmap();
        Ok(SurfacePixels { extent, rgba8 })
    }
}

fn unpack(mapped: &[u8], extent: Extent, row: u32, order: Order) -> Vec<u8> {
    let width = extent.width as usize;
    mapped
        .chunks_exact(row as usize)
        .take(extent.height as usize)
        .flat_map(|line| {
            let (texels, _) = line[..width * 4].as_chunks::<4>();
            texels.iter().flat_map(move |texel| order.rgba8(*texel))
        })
        .collect()
}

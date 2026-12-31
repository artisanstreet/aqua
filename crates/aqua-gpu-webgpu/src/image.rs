use std::sync::atomic::{AtomicU64, Ordering};

use aqua_graph::Extent;

static SERIALS: AtomicU64 = AtomicU64::new(1);

fn serial() -> u64 {
    SERIALS.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone)]
pub struct Image {
    pub texture: wgpu::Texture,
    pub view: wgpu::TextureView,
    pub format: wgpu::TextureFormat,
    pub extent: Extent,
    pub serial: u64,
}

impl Image {
    pub fn new(device: &wgpu::Device, extent: Extent, format: wgpu::TextureFormat) -> Self {
        let usage = wgpu::TextureUsages::COPY_SRC
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::RENDER_ATTACHMENT;
        let usage = match format {
            wgpu::TextureFormat::Rgba16Float
                if device.limits().max_storage_textures_per_shader_stage > 0 =>
            {
                usage | wgpu::TextureUsages::STORAGE_BINDING
            }
            _ => usage,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: size(extent),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        });
        Self::wrap(texture, extent)
    }

    pub fn wrap(texture: wgpu::Texture, extent: Extent) -> Self {
        let view = texture.create_view(&Default::default());
        Self {
            format: texture.format(),
            texture,
            view,
            extent,
            serial: serial(),
        }
    }
}

pub fn size(extent: Extent) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: extent.width,
        height: extent.height,
        depth_or_array_layers: 1,
    }
}

pub fn copy(texture: &wgpu::Texture, origin: [u32; 2]) -> wgpu::TexelCopyTextureInfo<'_> {
    wgpu::TexelCopyTextureInfo {
        texture,
        mip_level: 0,
        origin: wgpu::Origin3d {
            x: origin[0],
            y: origin[1],
            z: 0,
        },
        aspect: wgpu::TextureAspect::All,
    }
}

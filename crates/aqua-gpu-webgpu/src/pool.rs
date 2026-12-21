use std::collections::HashMap;

use aqua_graph::{Extent, TransientId, TransientTexture};

use crate::image::Image;

const IDLE_FRAMES: u32 = 8;

type Shape = (Extent, wgpu::TextureFormat);

struct Pooled {
    image: Image,
    idle: u32,
}

#[derive(Default)]
pub struct Transients {
    free: HashMap<Shape, Vec<Pooled>>,
}

impl Transients {
    pub fn release(&mut self) {
        self.free.clear();
    }

    pub fn bytes(&self) -> u64 {
        self.free
            .iter()
            .map(|((extent, format), images)| {
                let bytes = format
                    .block_copy_size(None)
                    .expect("invariant: transient textures have one copyable color plane");
                u64::from(extent.width)
                    * u64::from(extent.height)
                    * u64::from(bytes)
                    * images.len() as u64
            })
            .sum()
    }

    pub fn remove_idle(&mut self) -> bool {
        let mut evicted = false;
        self.free.retain(|_, list| {
            let count = list.len();
            list.retain(|pooled| pooled.idle == 0);
            evicted |= count != list.len();
            !list.is_empty()
        });
        evicted
    }

    pub fn lease(
        &mut self,
        device: &wgpu::Device,
        textures: &[TransientTexture],
    ) -> HashMap<TransientId, Image> {
        textures
            .iter()
            .map(|texture| {
                let shape = (texture.extent, crate::format(texture.format));
                let image = self.free.get_mut(&shape).and_then(Vec::pop).map_or_else(
                    || Image::new(device, shape.0, shape.1),
                    |pooled| pooled.image,
                );
                (texture.id, image)
            })
            .collect()
    }

    pub fn restore(&mut self, leased: HashMap<TransientId, Image>) {
        for pooled in self.free.values_mut().flatten() {
            pooled.idle += 1;
        }
        for list in self.free.values_mut() {
            list.retain(|pooled| pooled.idle <= IDLE_FRAMES);
        }
        self.free.retain(|_, list| !list.is_empty());
        for image in leased.into_values() {
            self.free
                .entry((image.extent, image.format))
                .or_default()
                .push(Pooled { image, idle: 0 });
        }
    }
}

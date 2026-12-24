use std::collections::HashMap;

use aqua_graph::{Extent, LayerFrame, TransientId, TransientTexture};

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
    retained: HashMap<TransientId, Image>,
}

impl Transients {
    pub fn release(&mut self) {
        self.free.clear();
        self.retained.clear();
    }

    pub fn bytes(&self) -> u64 {
        self.free
            .iter()
            .map(|((extent, format), images)| (*extent, *format, images.len() as u64))
            .chain(
                self.retained
                    .values()
                    .map(|image| (image.extent, image.format, 1)),
            )
            .map(|(extent, format, count)| {
                let bytes = format
                    .block_copy_size(None)
                    .expect("invariant: transient textures have one copyable color plane");
                u64::from(extent.width) * u64::from(extent.height) * u64::from(bytes) * count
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
        layers: &LayerFrame,
    ) -> HashMap<TransientId, Image> {
        let mut leased = HashMap::with_capacity(textures.len());
        for (id, image) in self.retained.drain() {
            if layers.reuses(id) {
                leased.insert(id, image);
            } else {
                self.free
                    .entry((image.extent, image.format))
                    .or_default()
                    .push(Pooled { image, idle: 0 });
            }
        }
        for texture in textures {
            if layers.reuses(texture.id) {
                assert!(
                    leased.contains_key(&texture.id),
                    "invariant: retained WebGPU layer {:?} has its previous texture",
                    texture.id
                );
                continue;
            }
            let shape = (texture.extent, crate::format(texture.format));
            let image = self.free.get_mut(&shape).and_then(Vec::pop).map_or_else(
                || Image::new(device, shape.0, shape.1),
                |pooled| pooled.image,
            );
            leased.insert(texture.id, image);
        }
        leased
    }

    pub fn restore(&mut self, leased: HashMap<TransientId, Image>, layers: &LayerFrame) {
        for pooled in self.free.values_mut().flatten() {
            pooled.idle += 1;
        }
        for list in self.free.values_mut() {
            list.retain(|pooled| pooled.idle <= IDLE_FRAMES);
        }
        self.free.retain(|_, list| !list.is_empty());
        for (id, image) in leased {
            if layers.retains(id) {
                self.retained.insert(id, image);
                continue;
            }
            self.free
                .entry((image.extent, image.format))
                .or_default()
                .push(Pooled { image, idle: 0 });
        }
    }
}

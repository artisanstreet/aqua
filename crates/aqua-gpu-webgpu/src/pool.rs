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

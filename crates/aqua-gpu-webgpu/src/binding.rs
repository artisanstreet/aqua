use std::collections::HashMap;

use crate::image::Image;

const IDLE_FRAMES: u64 = 8;

#[derive(Clone)]
pub enum Resource {
    Texture(Image),
    Sampler(wgpu::Sampler),
}

impl Resource {
    fn identity(&self) -> Identity {
        match self {
            Self::Texture(image) => Identity::Image(image.serial),
            Self::Sampler(sampler) => Identity::Sampler(sampler.clone()),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Identity {
    Image(u64),
    Sampler(wgpu::Sampler),
}

#[derive(Clone)]
pub struct Binding {
    pub layout: wgpu::BindGroupLayout,
    pub uniform_size: u64,
    pub resources: Vec<(u32, Resource)>,
}

#[derive(PartialEq, Eq, Hash)]
struct Key {
    layout: wgpu::BindGroupLayout,
    uniform_size: u64,
    resources: Vec<(u32, Identity)>,
}

struct Cached {
    group: wgpu::BindGroup,
    used: u64,
}

#[derive(Default)]
pub struct BindGroups {
    cached: HashMap<Key, Cached>,
    frame: u64,
}

impl BindGroups {
    pub fn invalidate(&mut self) {
        self.cached.clear();
    }

    pub fn finish_frame(&mut self) {
        let frame = self.frame;
        self.cached
            .retain(|_, cached| frame.saturating_sub(cached.used) <= IDLE_FRAMES);
        self.frame += 1;
    }

    pub fn group(
        &mut self,
        device: &wgpu::Device,
        uniforms: &wgpu::Buffer,
        binding: &Binding,
    ) -> wgpu::BindGroup {
        let key = Key {
            layout: binding.layout.clone(),
            uniform_size: binding.uniform_size,
            resources: binding
                .resources
                .iter()
                .map(|(slot, resource)| (*slot, resource.identity()))
                .collect(),
        };
        let frame = self.frame;
        let cached = self.cached.entry(key).or_insert_with(|| Cached {
            group: create(device, uniforms, binding),
            used: frame,
        });
        cached.used = frame;
        cached.group.clone()
    }
}

fn create(device: &wgpu::Device, uniforms: &wgpu::Buffer, binding: &Binding) -> wgpu::BindGroup {
    let mut entries = vec![wgpu::BindGroupEntry {
        binding: 0,
        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: uniforms,
            offset: 0,
            size: wgpu::BufferSize::new(binding.uniform_size),
        }),
    }];
    entries.extend(
        binding
            .resources
            .iter()
            .map(|(slot, resource)| wgpu::BindGroupEntry {
                binding: *slot,
                resource: match resource {
                    Resource::Texture(image) => wgpu::BindingResource::TextureView(&image.view),
                    Resource::Sampler(sampler) => wgpu::BindingResource::Sampler(sampler),
                },
            }),
    );
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &binding.layout,
        entries: &entries,
    })
}

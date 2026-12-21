use std::ops::Range;

const VERTEX_ALIGNMENT: usize = 16;
const MINIMUM_CAPACITY: u64 = 64 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot {
    pub offset: u32,
    pub size: u64,
}

pub struct Staging {
    vertices: Vec<u8>,
    uniforms: Vec<u8>,
    uniform_alignment: usize,
}

impl Staging {
    pub fn new(uniform_alignment: u32) -> Self {
        Self {
            vertices: Vec::new(),
            uniforms: Vec::new(),
            uniform_alignment: uniform_alignment as usize,
        }
    }

    pub fn reset(&mut self) {
        self.vertices.clear();
        self.uniforms.clear();
    }

    pub fn vertices(&mut self, bytes: &[u8]) -> Range<u64> {
        let start = self.vertices.len().next_multiple_of(VERTEX_ALIGNMENT);
        self.vertices.resize(start, 0);
        self.vertices.extend_from_slice(bytes);
        start as u64..self.vertices.len() as u64
    }

    pub fn uniform(&mut self, values: &[f32]) -> Slot {
        let start = self.uniforms.len().next_multiple_of(self.uniform_alignment);
        self.uniforms.resize(start, 0);
        self.uniforms
            .extend_from_slice(bytemuck::cast_slice(values));
        Slot {
            offset: u32::try_from(start).expect("invariant: a frame's uniforms fit in u32 offsets"),
            size: std::mem::size_of_val(values) as u64,
        }
    }
}

pub struct Ring {
    usage: wgpu::BufferUsages,
    buffer: Option<wgpu::Buffer>,
}

impl Ring {
    pub fn new(usage: wgpu::BufferUsages) -> Self {
        Self {
            usage: usage | wgpu::BufferUsages::COPY_DST,
            buffer: None,
        }
    }

    pub fn buffer(&self) -> &wgpu::Buffer {
        self.buffer
            .as_ref()
            .expect("invariant: a ring is written before it is bound")
    }

    fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, bytes: &[u8]) -> Growth {
        let needed = (bytes.len() as u64)
            .max(1)
            .next_multiple_of(wgpu::COPY_BUFFER_ALIGNMENT);
        let growth = match &self.buffer {
            Some(buffer) if buffer.size() >= needed => Growth::Kept,
            _ => {
                self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("Aqua WebGPU ring"),
                    size: needed.next_power_of_two().max(MINIMUM_CAPACITY),
                    usage: self.usage,
                    mapped_at_creation: false,
                }));
                Growth::Replaced
            }
        };
        if !bytes.is_empty() {
            queue.write_buffer(self.buffer(), 0, bytes);
        }
        growth
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Growth {
    Kept,
    Replaced,
}

pub struct Rings {
    vertices: Ring,
    uniforms: Ring,
}

impl Rings {
    pub fn new() -> Self {
        Self {
            vertices: Ring::new(wgpu::BufferUsages::VERTEX),
            uniforms: Ring::new(wgpu::BufferUsages::UNIFORM),
        }
    }

    pub fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        staging: &Staging,
    ) -> Growth {
        self.vertices.write(device, queue, &staging.vertices);
        self.uniforms.write(device, queue, &staging.uniforms)
    }

    pub fn vertices(&self) -> &wgpu::Buffer {
        self.vertices.buffer()
    }

    pub fn uniforms(&self) -> &wgpu::Buffer {
        self.uniforms.buffer()
    }
}

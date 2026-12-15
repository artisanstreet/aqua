use std::sync::Arc;

use aqua_media::decode::{pixel_count, MediaError};

#[derive(Debug)]
pub struct MonochromeImage {
    width: u32,
    height: u32,
    pub(crate) ink: [u8; 4],
    bits: Box<[u8]>,
}

impl MonochromeImage {
    pub fn from_fn(
        width: u32,
        height: u32,
        ink: [u8; 4],
        mut inked: impl FnMut(u32, u32) -> bool,
    ) -> Result<Self, MediaError> {
        let count = pixel_count(width, height)?;
        let mut bits = vec![0; count.div_ceil(8)];
        for y in 0..height {
            for x in 0..width {
                let index = (y * width + x) as usize;
                bits[index / 8] |= u8::from(inked(x, y)) << (index % 8);
            }
        }
        Ok(Self {
            width,
            height,
            ink,
            bits: bits.into_boxed_slice(),
        })
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn pixel_at(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let index = (y * self.width + x) as usize;
        let set = self.bits[index / 8] & (1 << (index % 8)) != 0;
        Some(if set { self.ink } else { [0; 4] })
    }

    pub(crate) fn bytes(&self) -> usize {
        self.bits.len()
    }

    pub(crate) fn expand_into(&self, ink: [u8; 4], rgba: &mut [u8]) {
        let palette = [[0; 4], ink];
        for (chunk, byte) in rgba.chunks_mut(32).zip(&self.bits) {
            for (bit, pixel) in chunk.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                *pixel = palette[usize::from((byte >> bit) & 1)];
            }
        }
    }

    pub(crate) fn expand(&self, ink: [u8; 4]) -> Vec<u8> {
        let mut rgba = vec![0; self.width as usize * self.height as usize * 4];
        self.expand_into(ink, &mut rgba);
        rgba
    }

    pub(crate) fn expand_arc(&self, ink: [u8; 4]) -> Arc<[u8]> {
        let len = self.width as usize * self.height as usize * 4;
        let mut rgba: Arc<[u8]> = std::iter::repeat_n(0u8, len).collect();
        self.expand_into(
            ink,
            Arc::get_mut(&mut rgba).expect("invariant: a freshly collected Arc is unique"),
        );
        rgba
    }
}

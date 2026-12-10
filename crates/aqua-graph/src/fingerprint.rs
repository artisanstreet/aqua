use aqua_core::geometry::Rect;
use aqua_core::Oklch;

use crate::Linear2;

const OFFSET_A: u64 = 0xcbf2_9ce4_8422_2325;
const PRIME_A: u64 = 0x0000_0100_0000_01b3;
const OFFSET_B: u64 = 0x8422_2325_cbf2_9ce4;
const PRIME_B: u64 = 0x0000_01b3_0000_0100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fingerprint(u64, u64);

#[derive(Clone, Copy, Debug)]
pub struct Hasher128 {
    a: u64,
    b: u64,
}

impl Default for Hasher128 {
    fn default() -> Self {
        Self {
            a: OFFSET_A,
            b: OFFSET_B,
        }
    }
}

impl Hasher128 {
    pub fn write_u64(&mut self, value: u64) {
        self.a = (self.a ^ value).wrapping_mul(PRIME_A);
        self.b = (self.b ^ value.rotate_left(31)).wrapping_mul(PRIME_B);
    }

    pub fn write_u32(&mut self, value: u32) {
        self.write_u64(u64::from(value));
    }

    pub fn write_usize(&mut self, value: usize) {
        self.write_u64(value as u64);
    }

    pub fn write_bool(&mut self, value: bool) {
        self.write_u32(u32::from(value));
    }

    pub fn write_f32(&mut self, value: f32) {
        let bits = if value == 0.0 { 0 } else { value.to_bits() };
        self.write_u32(bits);
    }

    pub fn write_f64(&mut self, value: f64) {
        let bits = if value == 0.0 { 0 } else { value.to_bits() };
        self.write_u64(bits);
    }

    pub fn write_bytes(&mut self, bytes: &[u8]) {
        self.write_usize(bytes.len());
        let (words, rest) = bytes.as_chunks::<8>();
        for word in words {
            self.write_u64(u64::from_le_bytes(*word));
        }
        if !rest.is_empty() {
            let mut word = [0u8; 8];
            word[..rest.len()].copy_from_slice(rest);
            self.write_u64(u64::from_le_bytes(word));
        }
    }

    pub fn write_rect(&mut self, rect: Rect) {
        self.write_f32(rect.x);
        self.write_f32(rect.y);
        self.write_f32(rect.w);
        self.write_f32(rect.h);
    }

    pub fn write_opt_rect(&mut self, rect: Option<Rect>) {
        match rect {
            Some(rect) => {
                self.write_u32(1);
                self.write_rect(rect);
            }
            None => self.write_u32(0),
        }
    }

    pub fn write_oklch(&mut self, color: Oklch) {
        self.write_f32(color.l);
        self.write_f32(color.c);
        self.write_f32(color.h);
        self.write_f32(color.alpha);
    }

    pub fn write_linear(&mut self, linear: Linear2) {
        for value in linear.pack() {
            self.write_f32(value);
        }
    }

    #[must_use]
    pub fn finish(self) -> Fingerprint {
        Fingerprint(self.a, self.b)
    }
}

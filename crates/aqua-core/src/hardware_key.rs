#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HidUsage(u16);

impl HidUsage {
    pub const fn new(usage: u16) -> Self {
        Self(usage)
    }

    pub const fn get(self) -> u16 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KeyChange {
    Down,
    Repeat,
    Up,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HardwareKey {
    pub usage: HidUsage,
    pub change: KeyChange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum KeyboardCapture {
    #[default]
    Released,
    Held,
}

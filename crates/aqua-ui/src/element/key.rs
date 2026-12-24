use std::hash::Hash;

/// User key: hashed with a fixed seed at mount for keyed reconciliation.
/// Anything the macro's `.with_key(expr)` accepts must convert into this.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    /// String key.
    Str(String),
    /// Integer keys (stable `Display` mapping is NOT used; the value hashes).
    U64(u64),
    /// Integer keys.
    U32(u32),
    /// Integer keys.
    Usize(usize),
    /// Integer keys.
    I32(i32),
}

impl From<&str> for Key {
    fn from(v: &str) -> Self {
        Key::Str(v.to_owned())
    }
}

impl From<String> for Key {
    fn from(v: String) -> Self {
        Key::Str(v)
    }
}

impl From<u64> for Key {
    fn from(v: u64) -> Self {
        Key::U64(v)
    }
}

impl From<u32> for Key {
    fn from(v: u32) -> Self {
        Key::U32(v)
    }
}

impl From<usize> for Key {
    fn from(v: usize) -> Self {
        Key::Usize(v)
    }
}

impl From<i32> for Key {
    fn from(v: i32) -> Self {
        Key::I32(v)
    }
}

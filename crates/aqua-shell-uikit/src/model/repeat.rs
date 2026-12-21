use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RepeatTiming {
    pub delay: Duration,
    pub interval: Duration,
}

impl RepeatTiming {
    pub const IPADOS: Self = Self {
        delay: Duration::from_millis(500),
        interval: Duration::from_millis(83),
    };
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyRepeat<T> {
    Idle,
    Held { usage: isize, action: T },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepeatChange {
    Start,
    Stop,
    Keep,
}

impl<T> KeyRepeat<T> {
    pub fn press(&mut self, usage: isize, action: Option<T>) -> RepeatChange {
        let was_held = matches!(self, KeyRepeat::Held { .. });
        *self = match action {
            Some(action) => KeyRepeat::Held { usage, action },
            None => KeyRepeat::Idle,
        };
        match (was_held, &*self) {
            (_, KeyRepeat::Held { .. }) => RepeatChange::Start,
            (true, KeyRepeat::Idle) => RepeatChange::Stop,
            (false, KeyRepeat::Idle) => RepeatChange::Keep,
        }
    }

    pub fn release(&mut self, released: isize) -> RepeatChange {
        match self {
            KeyRepeat::Held { usage, .. } if *usage == released => {
                *self = KeyRepeat::Idle;
                RepeatChange::Stop
            }
            KeyRepeat::Held { .. } | KeyRepeat::Idle => RepeatChange::Keep,
        }
    }

    pub fn clear(&mut self) -> RepeatChange {
        match std::mem::replace(self, KeyRepeat::Idle) {
            KeyRepeat::Held { .. } => RepeatChange::Stop,
            KeyRepeat::Idle => RepeatChange::Keep,
        }
    }

    pub fn action(&self) -> Option<&T> {
        match self {
            KeyRepeat::Held { action, .. } => Some(action),
            KeyRepeat::Idle => None,
        }
    }
}

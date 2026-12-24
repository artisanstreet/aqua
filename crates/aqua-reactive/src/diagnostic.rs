use std::fmt;
use std::panic::Location;

use crate::NodeId;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WriteSite {
    pub type_name: &'static str,
    pub at: &'static Location<'static>,
}

impl WriteSite {
    #[must_use]
    #[track_caller]
    pub fn here<T: ?Sized>() -> Self {
        Self {
            type_name: std::any::type_name::<T>(),
            at: Location::caller(),
        }
    }
}

impl fmt::Display for WriteSite {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "signal {} written at {}", self.type_name, self.at)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Origin {
    #[cfg(debug_assertions)]
    at: &'static Location<'static>,
}

impl Origin {
    #[must_use]
    #[inline]
    #[track_caller]
    pub fn here() -> Self {
        Self {
            #[cfg(debug_assertions)]
            at: Location::caller(),
        }
    }

    #[must_use]
    #[inline]
    pub fn at(self) -> Option<&'static Location<'static>> {
        #[cfg(debug_assertions)]
        return Some(self.at);
        #[cfg(not(debug_assertions))]
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GraphDiagnostic {
    UntrackedBuildRead {
        signal: NodeId,
        created_at: &'static Location<'static>,
        at: &'static Location<'static>,
    },
    EffectLoop {
        effect_at: &'static Location<'static>,
        write: WriteSite,
    },
}

impl GraphDiagnostic {
    #[must_use]
    pub fn at(&self) -> &'static Location<'static> {
        match self {
            Self::UntrackedBuildRead { at, .. } => at,
            Self::EffectLoop { effect_at, .. } => effect_at,
        }
    }
}

impl fmt::Display for GraphDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UntrackedBuildRead { created_at, at, .. } => write!(
                f,
                "{at}: the signal created at {created_at} is read once while the view is built, \
                 so later writes never reach the screen. Pass the signal itself to the element, \
                 or choose the content with Switch::new(signal, ..)."
            ),
            Self::EffectLoop { effect_at, write } => write!(
                f,
                "{effect_at}: this effect keeps queueing itself: each of its runs leads to the write \
                 of the {} at {}, which makes it run again, and the flush stopped before the value \
                 settled. Compute the value with scope.derive(..), or write it only when it \
                 differs.",
                write.type_name, write.at
            ),
        }
    }
}

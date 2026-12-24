use std::fmt;
use std::panic::Location;

use aqua_core::NodeId;
use aqua_reactive::WriteSite;

use crate::element::Key;
use crate::program::NodeProperty;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CauseKind {
    Signal(WriteSite),
    Timer,
    Animation,
    Input,
    Resize,
    Message,
    Image,
    Request,
}

impl fmt::Display for CauseKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Signal(write) => write!(f, "the {write}"),
            Self::Timer => f.write_str("a timer"),
            Self::Animation => f.write_str("an animation frame"),
            Self::Input => f.write_str("input"),
            Self::Resize => f.write_str("a resize"),
            Self::Message => f.write_str("a message to the app"),
            Self::Image => f.write_str("a loaded image"),
            Self::Request => f.write_str("a requested frame"),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum UiDiagnostic {
    DuplicateKey {
        key: Key,
        first: &'static Location<'static>,
        second: &'static Location<'static>,
    },
    UnboundedList {
        rows_built: usize,
        rows_visible: usize,
        at: &'static Location<'static>,
    },
    HiddenViewInput {
        at: &'static Location<'static>,
    },
    LayoutCycle {
        nodes: Vec<NodeId>,
        at: &'static Location<'static>,
    },
    AnimatedByRebuild {
        node: NodeId,
        property: NodeProperty,
        at: &'static Location<'static>,
    },
    UnchangedRebuild {
        cause: CauseKind,
        unchanged: usize,
        at: &'static Location<'static>,
    },
    BlockedUiThread {
        entry: &'static str,
        at: &'static Location<'static>,
    },
}

impl UiDiagnostic {
    #[must_use]
    pub fn at(&self) -> &'static Location<'static> {
        match self {
            Self::DuplicateKey { second, .. } => second,
            Self::UnboundedList { at, .. }
            | Self::HiddenViewInput { at }
            | Self::LayoutCycle { at, .. }
            | Self::AnimatedByRebuild { at, .. }
            | Self::UnchangedRebuild { at, .. }
            | Self::BlockedUiThread { at, .. } => at,
        }
    }
}

impl fmt::Display for UiDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DuplicateKey { key, first, second } => write!(
                f,
                "{second}: this element has the key {key:?}, which its sibling from {first} \
                 already has, so the two can swap state when the children change. Give every \
                 child a key of its own, such as the id of the item it shows."
            ),
            Self::UnboundedList {
                rows_built,
                rows_visible,
                at,
            } => write!(
                f,
                "{at}: this list built {rows_built} rows but {rows_visible} are visible. It has \
                 no bounded ancestor on its scroll axis. Put it in a Scroll or give it a height."
            ),
            Self::HiddenViewInput { at } => write!(
                f,
                "{at}: this view was skipped because its inputs are equal, but building it again \
                 gives a different result, so it reads something that is not an input. Pass that \
                 value in the inputs of the view, or read it from a signal."
            ),
            Self::LayoutCycle { nodes, at } => write!(
                f,
                "{at}: the layout of this element never settles: {} nodes returned to a size \
                 they already had in this frame. Do not let a size depend on content that is \
                 chosen from that same size; give the element a fixed or parent-relative size.",
                nodes.len()
            ),
            Self::AnimatedByRebuild { property, at, .. } => write!(
                f,
                "{at}: this rebuild animates the {property} of an element, one rebuild per frame. \
                 Declare a transition or a Timeline on the element, or bind the {property} to a \
                 signal, and build it once."
            ),
            Self::UnchangedRebuild {
                cause,
                unchanged,
                at,
            } => write!(
                f,
                "{at}: this rebuild was caused by {cause} and changed nothing in {unchanged} \
                 elements. Bind the changing value to a signal, or stop its source when the \
                 value settles."
            ),
            Self::BlockedUiThread { entry, at } => write!(
                f,
                "{at}: {entry} blocks the UI thread, so no window can draw or take input until \
                 it returns. Call it inside task(..) or load(..) and show the result from the \
                 signal they return."
            ),
        }
    }
}

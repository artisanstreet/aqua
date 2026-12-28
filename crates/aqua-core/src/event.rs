use crate::geometry::{Point, Size};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PointerKind {
    Mouse,
    Touch,
    Pen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PointerButton {
    Primary,
    Secondary,
    Middle,
    Extra(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Modifiers {
    bits: u8,
}

impl Modifiers {
    pub const NONE: Modifiers = Modifiers { bits: 0 };
    pub const SHIFT: Modifiers = Modifiers { bits: 1 };
    pub const CONTROL: Modifiers = Modifiers { bits: 2 };
    pub const ALT: Modifiers = Modifiers { bits: 4 };
    pub const LOGO: Modifiers = Modifiers { bits: 8 };

    #[must_use]
    pub fn is_empty(self) -> bool {
        self.bits == 0
    }

    #[must_use]
    pub fn contains(self, flag: Modifiers) -> bool {
        self.bits & flag.bits == flag.bits
    }

    #[must_use]
    pub fn union(self, other: Modifiers) -> Modifiers {
        Modifiers {
            bits: self.bits | other.bits,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PointerEvent {
    pub contact: u64,
    pub kind: PointerKind,
    pub position: Point,
    pub buttons: u8,
    pub detail: PointerDetail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Reading<T> {
    Reported(T),
    #[default]
    NotReported,
}

impl<T> Reading<T> {
    pub fn reported(self) -> Option<T> {
        match self {
            Self::Reported(value) => Some(value),
            Self::NotReported => None,
        }
    }

    pub fn map<U>(self, change: impl FnOnce(T) -> U) -> Reading<U> {
        match self {
            Self::Reported(value) => Reading::Reported(change(value)),
            Self::NotReported => Reading::NotReported,
        }
    }
}

impl<T> From<Option<T>> for Reading<T> {
    fn from(value: Option<T>) -> Self {
        match value {
            Some(value) => Self::Reported(value),
            None => Self::NotReported,
        }
    }
}

fn finite_within(value: f32, low: f32, high: f32) -> Option<f32> {
    value.is_finite().then(|| value.clamp(low, high))
}

#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Pressure(f32);

impl Pressure {
    pub fn new(normalized: f32) -> Option<Self> {
        finite_within(normalized, 0.0, 1.0).map(Self)
    }

    pub fn get(self) -> f32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct TangentialPressure(f32);

impl TangentialPressure {
    pub fn new(normalized: f32) -> Option<Self> {
        finite_within(normalized, -1.0, 1.0).map(Self)
    }

    pub fn get(self) -> f32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tilt {
    x_degrees: f32,
    y_degrees: f32,
}

impl Tilt {
    pub fn new(x_degrees: f32, y_degrees: f32) -> Option<Self> {
        Some(Self {
            x_degrees: finite_within(x_degrees, -90.0, 90.0)?,
            y_degrees: finite_within(y_degrees, -90.0, 90.0)?,
        })
    }

    pub fn x_degrees(self) -> f32 {
        self.x_degrees
    }

    pub fn y_degrees(self) -> f32 {
        self.y_degrees
    }
}

#[derive(Debug, Clone, Copy, PartialEq, PartialOrd)]
pub struct Twist(f32);

impl Twist {
    pub fn new(clockwise_degrees: f32) -> Option<Self> {
        clockwise_degrees
            .is_finite()
            .then(|| Self(clockwise_degrees.rem_euclid(360.0)))
    }

    pub fn clockwise_degrees(self) -> f32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContactSize(Size);

impl ContactSize {
    pub fn new(width: f32, height: f32) -> Option<Self> {
        (width.is_finite() && height.is_finite()).then(|| Self(Size::new(width, height)))
    }

    pub fn get(self) -> Size {
        self.0
    }

    #[must_use]
    pub fn scaled(self, factor: f32) -> Option<Self> {
        Self::new(self.0.w * factor, self.0.h * factor)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PointerDetail {
    pub pressure: Reading<Pressure>,
    pub tangential_pressure: Reading<TangentialPressure>,
    pub tilt: Reading<Tilt>,
    pub twist: Reading<Twist>,
    pub contact_size: Reading<ContactSize>,
}

impl PointerDetail {
    pub const NOT_REPORTED: Self = Self {
        pressure: Reading::NotReported,
        tangential_pressure: Reading::NotReported,
        tilt: Reading::NotReported,
        twist: Reading::NotReported,
        contact_size: Reading::NotReported,
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TextPurpose {
    #[default]
    Plain,
    Prose,
    Email,
    Username,
    Phone,
    OneTimeCode,
    Password,
    Url,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditMenu {
    Reading,
    Field {
        selected: bool,
        filled: bool,
        secret: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TextExit {
    Tapped(Point),
    PulledDown(Point),
    Dismissed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TouchTarget {
    HorizontalDrag,
    Transform,
    Scroll,
    Drag,
    Text,
    Contacts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScrollSource {
    Wheel,
    Fingers,
    Touch,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScrollDelta {
    Pixels { x: f32, y: f32 },
    Lines { x: f32, y: f32 },
}

impl ScrollDelta {
    pub const LINE_UNITS: f32 = 16.0;
    pub const NOTCH_PIXELS: f32 = 77.7;

    pub fn logical(self) -> Point {
        match self {
            Self::Pixels { x, y } => Point::new(x, y),
            Self::Lines { x, y } => Point::new(x * Self::LINE_UNITS, y * Self::LINE_UNITS),
        }
    }

    pub fn is_zero(self) -> bool {
        let Point { x, y } = self.logical();
        x == 0.0 && y == 0.0
    }

    pub fn combined(self, next: ScrollDelta) -> Option<ScrollDelta> {
        match (self, next) {
            (Self::Pixels { x, y }, Self::Pixels { x: dx, y: dy }) => Some(Self::Pixels {
                x: x + dx,
                y: y + dy,
            }),
            (Self::Lines { x, y }, Self::Lines { x: dx, y: dy }) => Some(Self::Lines {
                x: x + dx,
                y: y + dy,
            }),
            (Self::Pixels { .. }, Self::Lines { .. })
            | (Self::Lines { .. }, Self::Pixels { .. }) => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Phase {
    Began,
    Changed,
    Ended,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScrollPhase {
    NotReported,
    Contact(Phase),
    Momentum(Phase),
}

impl ScrollPhase {
    pub fn coalesces_with(self, next: ScrollPhase) -> bool {
        matches!(
            (self, next),
            (Self::NotReported, Self::NotReported)
                | (Self::Contact(Phase::Changed), Self::Contact(Phase::Changed))
                | (
                    Self::Momentum(Phase::Changed),
                    Self::Momentum(Phase::Changed)
                )
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Gesture {
    Magnify { ratio: f32 },
    Rotate { clockwise_radians: f32 },
    Swipe { fingers: u32, x: f32, y: f32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    Char(char),
    Named(NamedKey),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NamedKey {
    Enter,
    Tab,
    Backspace,
    Delete,
    Insert,
    ContextMenu,
    Escape,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    Function(u8),
    Unidentified,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyEvent {
    pub key: Key,
    pub modifiers: Modifiers,
    pub repeat: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PreeditUnderline {
    None,
    Thin,
    Thick,
    Dotted,
    Dashed,
    Squiggly,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreeditClause {
    pub range: std::ops::Range<usize>,
    pub underline: PreeditUnderline,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ImeEvent {
    Start,
    Update {
        marked: String,
        cursor: Option<(usize, usize)>,
        clauses: Vec<PreeditClause>,
    },
    Commit {
        text: String,
    },
    Cancel,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InputEvent {
    PointerMove(PointerEvent),
    PointerDown(PointerEvent, PointerButton),
    PointerUp(PointerEvent, PointerButton),
    PointerCancel {
        contact: u64,
    },
    PointerLeft,
    Scroll {
        at: Point,
        delta: ScrollDelta,
        source: ScrollSource,
        phase: ScrollPhase,
    },
    Gesture {
        at: Point,
        phase: Phase,
        gesture: Gesture,
    },
    KeyDown(KeyEvent),
    KeyUp(KeyEvent),
    ModifiersChanged(Modifiers),
    TextInput {
        text: String,
    },
    Ime(ImeEvent),
    ImeReplace {
        start: u32,
        end: u32,
        text: String,
    },
    ImeSelect {
        start: u32,
        end: u32,
        reversed: bool,
    },
    Focused(bool),
}

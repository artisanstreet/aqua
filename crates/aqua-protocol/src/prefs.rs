use aqua_core::{Reading, Srgba8};

use crate::shell::ColorScheme;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PrefState {
    On,
    Off,
    #[default]
    Unknown,
}

impl PrefState {
    pub fn is_on(self) -> bool {
        matches!(self, PrefState::On)
    }

    pub fn parse_override(text: &str) -> Option<PrefState> {
        match text.to_ascii_lowercase().as_str() {
            "1" | "true" | "yes" => Some(PrefState::On),
            "0" | "false" | "no" => Some(PrefState::Off),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubpixelOrder {
    Rgb,
    Bgr,
    VerticalRgb,
    VerticalBgr,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FontSmoothing {
    #[default]
    Unknown,
    Off,
    Grayscale,
    Subpixel(SubpixelOrder),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FontHinting {
    #[default]
    Unknown,
    None,
    Slight,
    Medium,
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DesktopText {
    pub smoothing: FontSmoothing,
    pub hinting: FontHinting,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreferenceSource {
    EnvOverride,
    WindowsSystem,
    Portal,
    AppKit,
    UIKit,
    Browser,
    Fallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemColors {
    pub canvas: Srgba8,
    pub canvas_text: Srgba8,
    pub link_text: Srgba8,
    pub gray_text: Srgba8,
    pub highlight: Srgba8,
    pub highlight_text: Srgba8,
    pub button_face: Srgba8,
    pub button_text: Srgba8,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ForcedColors {
    #[default]
    Unknown,
    Off,
    On {
        theme: Reading<String>,
        palette: Reading<SystemColors>,
    },
}

impl ForcedColors {
    pub const ON_WITHOUT_DETAIL: Self = Self::On {
        theme: Reading::NotReported,
        palette: Reading::NotReported,
    };

    pub fn is_on(&self) -> bool {
        matches!(self, Self::On { .. })
    }

    pub fn from_state(state: PrefState) -> Self {
        match state {
            PrefState::On => Self::ON_WITHOUT_DETAIL,
            PrefState::Off => Self::Off,
            PrefState::Unknown => Self::Unknown,
        }
    }

    pub fn palette(&self) -> Option<SystemColors> {
        match self {
            Self::On { palette, .. } => palette.reported(),
            Self::Off | Self::Unknown => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemPrefs {
    pub reduce_motion: PrefState,
    pub reduce_transparency: PrefState,
    pub high_contrast: PrefState,
    pub forced_colors: ForcedColors,
    pub accent: Reading<Srgba8>,
    pub text_scale: TextScale,
    pub theme: ColorScheme,
    pub source: PreferenceSource,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextScale(u16);

impl TextScale {
    pub const NORMAL: Self = Self(100);
    pub const SMALLEST: Self = Self(50);
    pub const LARGEST: Self = Self(400);

    pub fn from_percent(percent: u32) -> Self {
        Self(percent.clamp(u32::from(Self::SMALLEST.0), u32::from(Self::LARGEST.0)) as u16)
    }

    pub fn percent(self) -> u16 {
        self.0
    }

    pub fn factor(self) -> f32 {
        f32::from(self.0) / 100.0
    }
}

impl Default for TextScale {
    fn default() -> Self {
        Self::NORMAL
    }
}

impl SystemPrefs {
    pub fn fallback() -> Self {
        Self {
            reduce_motion: PrefState::Unknown,
            reduce_transparency: PrefState::Unknown,
            high_contrast: PrefState::Unknown,
            forced_colors: ForcedColors::Unknown,
            accent: Reading::NotReported,
            text_scale: TextScale::NORMAL,
            theme: ColorScheme::Unknown,
            source: PreferenceSource::Fallback,
        }
    }

    pub fn with_overrides(mut self, lookup: impl Fn(&str) -> Option<String>) -> Self {
        let mut overridden = false;
        for (slot, name) in [
            (&mut self.reduce_motion, "AQUA_PREF_REDUCED_MOTION"),
            (
                &mut self.reduce_transparency,
                "AQUA_PREF_REDUCED_TRANSPARENCY",
            ),
            (&mut self.high_contrast, "AQUA_PREF_HIGH_CONTRAST"),
        ] {
            if let Some(state) = lookup(name).and_then(|v| PrefState::parse_override(&v)) {
                *slot = state;
                overridden = true;
            }
        }
        if let Some(state) =
            lookup("AQUA_PREF_FORCED_COLORS").and_then(|v| PrefState::parse_override(&v))
        {
            self.forced_colors = ForcedColors::from_state(state);
            overridden = true;
        }
        if let Some(scale) = lookup("AQUA_PREF_TEXT_SCALE").and_then(|v| v.trim().parse().ok()) {
            self.text_scale = TextScale::from_percent(scale);
            overridden = true;
        }
        if overridden {
            self.source = PreferenceSource::EnvOverride;
        }
        self
    }
}

pub fn should_reduce_motion(prefs: &SystemPrefs) -> bool {
    prefs.reduce_motion.is_on()
}

pub fn prefers_opaque_frame(prefs: &SystemPrefs) -> bool {
    prefs.high_contrast.is_on() || prefs.forced_colors.is_on() || prefs.reduce_transparency.is_on()
}

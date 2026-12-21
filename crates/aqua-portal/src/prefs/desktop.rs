use std::time::Duration;

use aqua_core::{ClickSettings, Point, Reading as Reported, Srgba8};
use aqua_protocol::prefs::{
    DesktopText, FontHinting, FontSmoothing, ForcedColors, PrefState, PreferenceSource,
    SubpixelOrder, SystemPrefs, TextScale,
};
use aqua_protocol::ColorScheme;

pub(crate) const NAMESPACES: &[&str] = &[
    "org.freedesktop.appearance",
    "org.gnome.desktop.interface",
    "org.gnome.desktop.a11y.interface",
    "org.gnome.desktop.peripherals.mouse",
    "org.kde.kdeglobals.KDE",
    "org.kde.kdeglobals.General",
];

const DEFAULT_DOUBLE_CLICK: Duration = Duration::from_millis(400);
const DOUBLE_CLICK_DISTANCE: f32 = 5.0;
const KDE_DEFAULT_FONT_POINTS: f64 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Key {
    ColorScheme,
    Contrast,
    ReducedMotion,
    EnableAnimations,
    HighContrast,
    TextScaling,
    GnomeDoubleClick,
    KdeDoubleClick,
    GnomeAntialiasing,
    GnomeHinting,
    GnomeSubpixelOrder,
    KdeAntialias,
    KdeHintStyle,
    KdeSubPixel,
    KdeFont,
    Accent,
    KdeAccent,
}

impl Key {
    pub(crate) fn parse(namespace: &str, name: &str) -> Option<Key> {
        match (namespace, name) {
            ("org.freedesktop.appearance", "color-scheme") => Some(Key::ColorScheme),
            ("org.freedesktop.appearance", "contrast") => Some(Key::Contrast),
            ("org.freedesktop.appearance", "reduced-motion") => Some(Key::ReducedMotion),
            ("org.gnome.desktop.interface", "enable-animations") => Some(Key::EnableAnimations),
            ("org.gnome.desktop.interface", "text-scaling-factor") => Some(Key::TextScaling),
            ("org.gnome.desktop.a11y.interface", "high-contrast") => Some(Key::HighContrast),
            ("org.gnome.desktop.peripherals.mouse", "double-click") => Some(Key::GnomeDoubleClick),
            ("org.kde.kdeglobals.KDE", "DoubleClickInterval") => Some(Key::KdeDoubleClick),
            ("org.gnome.desktop.interface", "font-antialiasing") => Some(Key::GnomeAntialiasing),
            ("org.gnome.desktop.interface", "font-hinting") => Some(Key::GnomeHinting),
            ("org.gnome.desktop.interface", "font-rgba-order") => Some(Key::GnomeSubpixelOrder),
            ("org.kde.kdeglobals.General", "XftAntialias") => Some(Key::KdeAntialias),
            ("org.kde.kdeglobals.General", "XftHintStyle") => Some(Key::KdeHintStyle),
            ("org.kde.kdeglobals.General", "XftSubPixel") => Some(Key::KdeSubPixel),
            ("org.kde.kdeglobals.General", "font") => Some(Key::KdeFont),
            ("org.kde.kdeglobals.General", "AccentColor") => Some(Key::KdeAccent),
            ("org.freedesktop.appearance", "accent-color") => Some(Key::Accent),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Reading {
    Unsigned(u64),
    Signed(i64),
    Float(f64),
    Bool(bool),
    Text(String),
    Triple([f64; 3]),
}

impl Reading {
    fn unsigned(&self) -> Option<u64> {
        match self {
            Reading::Unsigned(value) => Some(*value),
            Reading::Signed(value) => u64::try_from(*value).ok(),
            Reading::Text(text) => text.trim().parse().ok(),
            Reading::Float(_) | Reading::Bool(_) | Reading::Triple(_) => None,
        }
    }

    fn float(&self) -> Option<f64> {
        match self {
            Reading::Float(value) => Some(*value),
            Reading::Text(text) => text.trim().parse().ok(),
            Reading::Unsigned(_) | Reading::Signed(_) | Reading::Bool(_) | Reading::Triple(_) => {
                None
            }
        }
    }

    fn flag(&self) -> Option<bool> {
        match self {
            Reading::Bool(value) => Some(*value),
            Reading::Text(text) => match text.trim() {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            },
            Reading::Unsigned(_) | Reading::Signed(_) | Reading::Float(_) | Reading::Triple(_) => {
                None
            }
        }
    }

    fn word(&self) -> Option<&str> {
        match self {
            Reading::Text(text) => Some(text.trim()),
            Reading::Unsigned(_)
            | Reading::Signed(_)
            | Reading::Float(_)
            | Reading::Bool(_)
            | Reading::Triple(_) => None,
        }
    }

    fn triple(&self) -> Option<[f64; 3]> {
        match self {
            Reading::Triple(values) => Some(*values),
            Reading::Unsigned(_)
            | Reading::Signed(_)
            | Reading::Float(_)
            | Reading::Bool(_)
            | Reading::Text(_) => None,
        }
    }

    fn preference(&self) -> Option<PrefState> {
        match self.unsigned() {
            Some(0) => Some(PrefState::Off),
            Some(1) => Some(PrefState::On),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Desktop {
    scheme: Option<ColorScheme>,
    contrast: Option<PrefState>,
    reduced_motion: Option<PrefState>,
    animations: Option<bool>,
    high_contrast: Option<bool>,
    text_scale: Option<TextScale>,
    double_click: Option<Duration>,
    gnome_antialiasing: Option<Antialiasing>,
    gnome_order: Option<SubpixelOrder>,
    kde_antialias: Option<bool>,
    kde_subpixel: Option<KdeSubpixel>,
    hinting: Option<FontHinting>,
    kde_text_scale: Option<TextScale>,
    accent: Option<Accent>,
    kde_accent: Option<Srgba8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Accent {
    Unset,
    Chosen(Srgba8),
}

fn portal_accent([red, green, blue]: [f64; 3]) -> Accent {
    let channels = [red, green, blue];
    match channels.iter().all(|value| (0.0..=1.0).contains(value)) {
        true => {
            let [red, green, blue] = channels.map(|value| (value * 255.0).round() as u8);
            Accent::Chosen(Srgba8::new(red, green, blue, 255))
        }
        false => Accent::Unset,
    }
}

fn kde_accent(text: &str) -> Option<Srgba8> {
    let mut channels = text.split(',').map(|part| part.trim().parse::<u8>());
    match (
        channels.next(),
        channels.next(),
        channels.next(),
        channels.next(),
    ) {
        (Some(Ok(red)), Some(Ok(green)), Some(Ok(blue)), None | Some(Ok(255)))
            if channels.next().is_none() =>
        {
            Some(Srgba8::new(red, green, blue, 255))
        }
        _ => None,
    }
}

fn kde_font_scale(description: &str) -> Option<TextScale> {
    let points: f64 = description.split(',').nth(1)?.trim().parse().ok()?;
    (points.is_finite() && points > 0.0)
        .then(|| TextScale::from_percent((points / KDE_DEFAULT_FONT_POINTS * 100.0).round() as u32))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KdeSubpixel {
    Off,
    On(SubpixelOrder),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Antialiasing {
    Off,
    Grayscale,
    Subpixel,
}

fn subpixel_order(word: &str) -> Option<SubpixelOrder> {
    match word {
        "rgb" => Some(SubpixelOrder::Rgb),
        "bgr" => Some(SubpixelOrder::Bgr),
        "vrgb" => Some(SubpixelOrder::VerticalRgb),
        "vbgr" => Some(SubpixelOrder::VerticalBgr),
        _ => None,
    }
}

fn smoothing(
    gnome: Option<Antialiasing>,
    gnome_order: Option<SubpixelOrder>,
    kde_antialias: Option<bool>,
    kde_subpixel: Option<KdeSubpixel>,
) -> FontSmoothing {
    match (gnome, kde_antialias, kde_subpixel) {
        (Some(Antialiasing::Off), _, _) => FontSmoothing::Off,
        (Some(Antialiasing::Grayscale), _, _) => FontSmoothing::Grayscale,
        (Some(Antialiasing::Subpixel), _, _) => {
            FontSmoothing::Subpixel(gnome_order.unwrap_or(SubpixelOrder::Rgb))
        }
        (None, Some(false), _) => FontSmoothing::Off,
        (None, _, Some(KdeSubpixel::On(order))) => FontSmoothing::Subpixel(order),
        (None, _, Some(KdeSubpixel::Off)) | (None, Some(true), None) => FontSmoothing::Grayscale,
        (None, None, None) => FontSmoothing::Unknown,
    }
}

fn hinting(word: &str) -> Option<FontHinting> {
    match word.strip_prefix("hint").unwrap_or(word) {
        "none" => Some(FontHinting::None),
        "slight" => Some(FontHinting::Slight),
        "medium" => Some(FontHinting::Medium),
        "full" => Some(FontHinting::Full),
        _ => None,
    }
}

fn either(primary: Option<PrefState>, secondary: Option<bool>) -> PrefState {
    match (primary, secondary) {
        (Some(PrefState::On), _) | (_, Some(true)) => PrefState::On,
        (Some(PrefState::Off), _) | (_, Some(false)) => PrefState::Off,
        _ => PrefState::Unknown,
    }
}

impl Desktop {
    pub(crate) fn set(&mut self, key: Key, reading: &Reading) {
        match key {
            Key::ColorScheme => {
                self.scheme = match reading.unsigned() {
                    Some(1) => Some(ColorScheme::Dark),
                    Some(2) => Some(ColorScheme::Light),
                    Some(_) => Some(ColorScheme::Unknown),
                    None => self.scheme,
                }
            }
            Key::Contrast => self.contrast = reading.preference().or(self.contrast),
            Key::ReducedMotion => {
                self.reduced_motion = reading.preference().or(self.reduced_motion)
            }
            Key::EnableAnimations => self.animations = reading.flag().or(self.animations),
            Key::HighContrast => self.high_contrast = reading.flag().or(self.high_contrast),
            Key::TextScaling => {
                self.text_scale = reading
                    .float()
                    .filter(|factor| factor.is_finite() && *factor > 0.0)
                    .map(|factor| TextScale::from_percent((factor * 100.0).round() as u32))
                    .or(self.text_scale)
            }
            Key::GnomeAntialiasing => {
                self.gnome_antialiasing = match reading.word() {
                    Some("none") => Some(Antialiasing::Off),
                    Some("grayscale") => Some(Antialiasing::Grayscale),
                    Some("rgba") => Some(Antialiasing::Subpixel),
                    _ => self.gnome_antialiasing,
                }
            }
            Key::GnomeSubpixelOrder => {
                self.gnome_order = reading.word().and_then(subpixel_order).or(self.gnome_order)
            }
            Key::KdeAntialias => self.kde_antialias = reading.flag().or(self.kde_antialias),
            Key::KdeSubPixel => {
                self.kde_subpixel = match reading.word() {
                    Some("none") => Some(KdeSubpixel::Off),
                    Some(word) => subpixel_order(word)
                        .map(KdeSubpixel::On)
                        .or(self.kde_subpixel),
                    None => self.kde_subpixel,
                }
            }
            Key::KdeFont => {
                self.kde_text_scale = reading
                    .word()
                    .and_then(kde_font_scale)
                    .or(self.kde_text_scale)
            }
            Key::Accent => self.accent = reading.triple().map(portal_accent).or(self.accent),
            Key::KdeAccent => {
                self.kde_accent = reading.word().and_then(kde_accent).or(self.kde_accent)
            }
            Key::GnomeHinting | Key::KdeHintStyle => {
                self.hinting = reading.word().and_then(hinting).or(self.hinting)
            }
            Key::GnomeDoubleClick | Key::KdeDoubleClick => {
                self.double_click = reading
                    .unsigned()
                    .filter(|millis| (1..=5_000).contains(millis))
                    .map(Duration::from_millis)
                    .or(self.double_click)
            }
        }
    }

    pub(crate) fn system_prefs(&self) -> SystemPrefs {
        SystemPrefs {
            reduce_motion: either(self.reduced_motion, self.animations.map(|on| !on)),
            reduce_transparency: PrefState::Unknown,
            high_contrast: either(self.contrast, self.high_contrast),
            forced_colors: ForcedColors::Unknown,
            accent: self.accent(),
            text_scale: self
                .text_scale
                .or(self.kde_text_scale)
                .unwrap_or(TextScale::NORMAL),
            theme: self.scheme.unwrap_or(ColorScheme::Unknown),
            source: PreferenceSource::Portal,
        }
    }

    fn accent(&self) -> Reported<Srgba8> {
        match self.accent {
            Some(Accent::Chosen(color)) => Reported::Reported(color),
            Some(Accent::Unset) => Reported::NotReported,
            None => self.kde_accent.into(),
        }
    }

    pub(crate) fn click_settings(&self) -> ClickSettings {
        click_settings(self.double_click.unwrap_or(DEFAULT_DOUBLE_CLICK))
    }

    pub(crate) fn text(&self) -> DesktopText {
        DesktopText {
            smoothing: smoothing(
                self.gnome_antialiasing,
                self.gnome_order,
                self.kde_antialias,
                self.kde_subpixel,
            ),
            hinting: self.hinting.unwrap_or(FontHinting::Unknown),
        }
    }
}

pub(crate) fn default_click_settings() -> ClickSettings {
    click_settings(DEFAULT_DOUBLE_CLICK)
}

fn click_settings(interval: Duration) -> ClickSettings {
    ClickSettings::new(
        interval,
        Point::new(DOUBLE_CLICK_DISTANCE, DOUBLE_CLICK_DISTANCE),
    )
    .unwrap_or_else(|| panic!("aqua: {interval:?} is not a valid double-click interval"))
}

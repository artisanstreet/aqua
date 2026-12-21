use aqua_core::{Reading, Srgba8};
use aqua_protocol::prefs::{
    ForcedColors, PrefState, PreferenceSource, SystemColors, SystemPrefs, TextScale,
};
use aqua_protocol::ColorScheme;
use windows::core::{BOOL, PCWSTR};
use windows::Win32::Graphics::Gdi::{
    GetSysColor, COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_HIGHLIGHT,
    COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT, SYS_COLOR_INDEX,
};
use windows::Win32::System::Registry::{
    RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ,
};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST,
    SYSTEM_PARAMETERS_INFO_ACTION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

pub use aqua_protocol::prefs::{prefers_opaque_frame, should_reduce_motion};

const PERSONALIZE: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize";
const ACCESSIBILITY: &str = "Software\\Microsoft\\Accessibility";
const DWM: &str = "Software\\Microsoft\\Windows\\DWM";

fn system_parameter(
    action: SYSTEM_PARAMETERS_INFO_ACTION,
    param: u32,
    data: *mut core::ffi::c_void,
) -> bool {
    unsafe {
        SystemParametersInfoW(
            action,
            param,
            Some(data),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    }
    .is_ok()
}

enum Contrast {
    Unread,
    Off,
    On { theme: Reading<String> },
}

fn contrast() -> Contrast {
    let mut info = HIGHCONTRASTW {
        cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let read = system_parameter(
        SPI_GETHIGHCONTRAST,
        info.cbSize,
        (&mut info as *mut HIGHCONTRASTW).cast(),
    );
    match (read, info.dwFlags.contains(HCF_HIGHCONTRASTON)) {
        (false, _) => Contrast::Unread,
        (true, false) => Contrast::Off,
        (true, true) => Contrast::On {
            theme: match info.lpszDefaultScheme.is_null() {
                true => Reading::NotReported,
                false => unsafe { info.lpszDefaultScheme.to_string() }
                    .ok()
                    .filter(|name| !name.is_empty())
                    .into(),
            },
        },
    }
}

fn system_color(index: SYS_COLOR_INDEX) -> Srgba8 {
    let [red, green, blue, _] = unsafe { GetSysColor(index) }.to_le_bytes();
    Srgba8::new(red, green, blue, 255)
}

fn system_colors() -> SystemColors {
    SystemColors {
        canvas: system_color(COLOR_WINDOW),
        canvas_text: system_color(COLOR_WINDOWTEXT),
        link_text: system_color(COLOR_HOTLIGHT),
        gray_text: system_color(COLOR_GRAYTEXT),
        highlight: system_color(COLOR_HIGHLIGHT),
        highlight_text: system_color(COLOR_HIGHLIGHTTEXT),
        button_face: system_color(COLOR_BTNFACE),
        button_text: system_color(COLOR_BTNTEXT),
    }
}

fn high_contrast(contrast: &Contrast) -> PrefState {
    match contrast {
        Contrast::Unread => PrefState::Unknown,
        Contrast::Off => PrefState::Off,
        Contrast::On { .. } => PrefState::On,
    }
}

fn forced_colors(contrast: Contrast) -> ForcedColors {
    match contrast {
        Contrast::Unread => ForcedColors::Unknown,
        Contrast::Off => ForcedColors::Off,
        Contrast::On { theme } => ForcedColors::On {
            theme,
            palette: Reading::Reported(system_colors()),
        },
    }
}

fn accent() -> Reading<Srgba8> {
    dword(HKEY_CURRENT_USER, DWM, "AccentColor")
        .map(|abgr| {
            let [red, green, blue, _] = abgr.to_le_bytes();
            Srgba8::new(red, green, blue, 255)
        })
        .into()
}

fn reduce_motion() -> PrefState {
    let mut animated = BOOL::from(false);
    let read = system_parameter(
        SPI_GETCLIENTAREAANIMATION,
        0,
        (&mut animated as *mut BOOL).cast(),
    );
    match (read, animated.as_bool()) {
        (false, _) => PrefState::Unknown,
        (true, true) => PrefState::Off,
        (true, false) => PrefState::On,
    }
}

fn reduce_transparency() -> PrefState {
    match dword(HKEY_CURRENT_USER, PERSONALIZE, "EnableTransparency") {
        None => PrefState::Unknown,
        Some(0) => PrefState::On,
        Some(_) => PrefState::Off,
    }
}

fn scheme() -> ColorScheme {
    match apps_use_dark_theme() {
        Some(true) => ColorScheme::Dark,
        Some(false) => ColorScheme::Light,
        None => ColorScheme::Unknown,
    }
}

pub fn system() -> SystemPrefs {
    let contrast = contrast();
    SystemPrefs {
        reduce_motion: reduce_motion(),
        reduce_transparency: reduce_transparency(),
        high_contrast: high_contrast(&contrast),
        forced_colors: forced_colors(contrast),
        accent: accent(),
        text_scale: dword(HKEY_CURRENT_USER, ACCESSIBILITY, "TextScaleFactor")
            .map_or(TextScale::NORMAL, TextScale::from_percent),
        theme: scheme(),
        source: PreferenceSource::WindowsSystem,
    }
}

pub fn query_with(lookup: impl Fn(&str) -> Option<String>) -> SystemPrefs {
    system().with_overrides(lookup)
}

pub fn query() -> SystemPrefs {
    query_with(|name| std::env::var(name).ok())
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn dword(root: HKEY, subkey: &str, value: &str) -> Option<u32> {
    let subkey = wide(subkey);
    let value = wide(value);
    let mut data = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            root,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut size),
        )
    };
    (status.0 == 0).then_some(data)
}

pub fn apps_use_dark_theme() -> Option<bool> {
    dword(HKEY_CURRENT_USER, PERSONALIZE, "AppsUseLightTheme").map(|light| light == 0)
}

pub fn build_number() -> Option<u32> {
    let subkey = wide("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion");
    let value = wide("CurrentBuildNumber");
    let mut buffer = [0u16; 32];
    let mut size = (buffer.len() * 2) as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            PCWSTR(value.as_ptr()),
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    (status.0 == 0)
        .then(|| {
            let len = (size as usize / 2).min(buffer.len());
            String::from_utf16_lossy(&buffer[..len])
                .trim_matches('\0')
                .trim()
                .parse()
                .ok()
        })
        .flatten()
}

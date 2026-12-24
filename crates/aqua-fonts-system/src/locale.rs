#[cfg(target_vendor = "apple")]
fn preferred() -> Option<String> {
    use objc2_core_foundation::{CFArray, CFLocale, CFString, CFType};
    let languages = CFLocale::preferred_languages()?;
    let languages: &CFArray<CFType> = unsafe { languages.cast_unchecked() };
    match languages.get(0)?.downcast::<CFString>() {
        Ok(name) => Some(name.to_string()),
        Err(_) => None,
    }
}

#[cfg(windows)]
fn preferred() -> Option<String> {
    use windows::Win32::Globalization::GetUserDefaultLocaleName;
    let mut locale = [0; 85];
    let length = unsafe { GetUserDefaultLocaleName(&mut locale) };
    (length > 1).then(|| String::from_utf16_lossy(&locale[..length as usize - 1]))
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
fn preferred() -> Option<String> {
    web_sys::window()?.navigator().language()
}

#[cfg(not(any(
    windows,
    target_vendor = "apple",
    all(target_arch = "wasm32", target_os = "unknown")
)))]
fn preferred() -> Option<String> {
    ["LC_ALL", "LC_CTYPE", "LANG", "LANGUAGE"]
        .into_iter()
        .find_map(|name| match std::env::var(name) {
            Ok(locale) if !locale.is_empty() => Some(locale),
            Ok(_) | Err(std::env::VarError::NotPresent | std::env::VarError::NotUnicode(_)) => None,
        })
}

pub fn system_locale() -> String {
    let locale = preferred().unwrap_or_else(|| "und".to_owned());
    normalize_locale(&locale)
}

pub fn normalize_locale(value: &str) -> String {
    let tag = value
        .split(['.', '@', ':'])
        .next()
        .expect("invariant: split yields at least one part")
        .trim();
    match tag {
        "" | "C" | "POSIX" => "und".to_owned(),
        tag => tag.replace('_', "-").to_ascii_lowercase(),
    }
}

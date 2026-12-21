use crate::instance::UrlScheme;

pub const MAX_LAUNCH_UNITS: usize = 1 << 19;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecondLaunch {
    working_directory: Vec<u16>,
    arguments: Vec<Vec<u16>>,
}

impl SecondLaunch {
    pub fn from_units(
        working_directory: Vec<u16>,
        arguments: impl IntoIterator<Item = Vec<u16>>,
    ) -> Self {
        Self {
            working_directory,
            arguments: arguments.into_iter().collect(),
        }
    }

    pub fn encode(&self) -> Option<Vec<u16>> {
        let items = || std::iter::once(&self.working_directory).chain(&self.arguments);
        let sound = items().all(|item| !item.contains(&0));
        let units: Vec<u16> = items()
            .flat_map(|item| item.iter().copied().chain(std::iter::once(0)))
            .collect();
        (sound && units.len() <= MAX_LAUNCH_UNITS).then_some(units)
    }

    pub fn decode(units: &[u16]) -> Option<Self> {
        let (last, body) = units.split_last()?;
        if *last != 0 || units.len() > MAX_LAUNCH_UNITS {
            return None;
        }
        let mut items = body.split(|unit| *unit == 0).map(<[u16]>::to_vec);
        let working_directory = items.next()?;
        Some(Self {
            working_directory,
            arguments: items.collect(),
        })
    }

    pub fn urls(&self, scheme: &UrlScheme) -> Vec<String> {
        self.arguments
            .iter()
            .filter_map(|argument| String::from_utf16(argument).ok())
            .filter(|argument| scheme.matches(argument))
            .collect()
    }

    #[cfg(windows)]
    pub fn working_directory(&self) -> std::path::PathBuf {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&self.working_directory).into()
    }

    #[cfg(windows)]
    pub fn arguments(&self) -> Vec<std::ffi::OsString> {
        use std::os::windows::ffi::OsStringExt;
        self.arguments
            .iter()
            .map(|argument| std::ffi::OsString::from_wide(argument))
            .collect()
    }
}

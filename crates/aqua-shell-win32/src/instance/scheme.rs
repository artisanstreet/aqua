const SYSTEM_SCHEMES: [&str; 6] = ["http", "https", "file", "ftp", "mailto", "javascript"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlScheme(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum UrlSchemeError {
    #[error("URL scheme {scheme:?} needs at least two characters")]
    TooShort { scheme: String },
    #[error("URL scheme {scheme:?} must start with a letter")]
    LeadingCharacter { scheme: String },
    #[error("URL scheme {scheme:?} contains {character:?}; only ASCII letters, digits, '+', '-' and '.' are allowed")]
    InvalidCharacter { scheme: String, character: char },
    #[error("URL scheme {scheme:?} belongs to the system, not to one app")]
    Reserved { scheme: String },
}

impl UrlScheme {
    pub fn new(scheme: impl Into<String>) -> Result<Self, UrlSchemeError> {
        let scheme = scheme.into().to_ascii_lowercase();
        let invalid = scheme
            .chars()
            .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')));
        match invalid {
            Some(character) => Err(UrlSchemeError::InvalidCharacter { scheme, character }),
            None if scheme.len() < 2 => Err(UrlSchemeError::TooShort { scheme }),
            None if !scheme.starts_with(|c: char| c.is_ascii_alphabetic()) => {
                Err(UrlSchemeError::LeadingCharacter { scheme })
            }
            None if SYSTEM_SCHEMES.contains(&scheme.as_str()) => {
                Err(UrlSchemeError::Reserved { scheme })
            }
            None => Ok(Self(scheme)),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn matches(&self, url: &str) -> bool {
        url.split_once(':')
            .is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case(&self.0))
    }
}

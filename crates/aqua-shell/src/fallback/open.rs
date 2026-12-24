use std::path::Path;

#[cfg(target_arch = "wasm32")]
use crate::open::Destination;
use crate::open::ExternalTarget;
pub use crate::open::OpenError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenTarget(ExternalTarget);

#[cfg(target_arch = "wasm32")]
const NO_FILES: &str = "a browser page cannot open or reveal files on this computer";

impl OpenTarget {
    pub fn url(input: &str) -> Result<Self, OpenError> {
        ExternalTarget::url(input).map(Self)
    }

    #[cfg(target_arch = "wasm32")]
    pub fn path(_path: &Path) -> Result<Self, OpenError> {
        Err(OpenError::Unsupported(NO_FILES))
    }

    #[cfg(target_arch = "wasm32")]
    pub fn reveal(_path: &Path) -> Result<Self, OpenError> {
        Err(OpenError::Unsupported(NO_FILES))
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn path(path: &Path) -> Result<Self, OpenError> {
        ExternalTarget::path(path).map(Self)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn reveal(path: &Path) -> Result<Self, OpenError> {
        ExternalTarget::reveal(path).map(Self)
    }

    #[cfg(target_arch = "wasm32")]
    pub fn execute(&self) -> Result<(), OpenError> {
        let failed =
            |error: web_sys::wasm_bindgen::JsValue| OpenError::Desktop(format!("{error:?}"));
        let browser = web_sys::window().ok_or(OpenError::Unsupported("no browser window"))?;
        match self.0.destination() {
            Destination::Url(url) if url.scheme() == "mailto" => {
                browser.location().set_href(url.as_str()).map_err(failed)
            }
            Destination::Url(url) => browser
                .open_with_url_and_target(url.as_str(), "_blank")
                .map_err(failed)?
                .ok_or_else(|| OpenError::Desktop("the browser blocked the new tab".into()))?
                .set_opener(&web_sys::wasm_bindgen::JsValue::NULL)
                .map_err(failed),
            Destination::Path(_) | Destination::Reveal(_) => Err(OpenError::Unsupported(NO_FILES)),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn execute(&self) -> Result<(), OpenError> {
        Err(OpenError::Unsupported(
            "this platform has no desktop shell backend",
        ))
    }
}

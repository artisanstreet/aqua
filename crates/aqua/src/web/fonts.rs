use std::future::Future;

use aqua_fonts_system::raster::canvas::BrowserFamilies;
use aqua_text::SharedFonts;
use wasm_bindgen::{prelude::wasm_bindgen, JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::js_sys::{Array, Error, Object, Promise, Reflect};
use web_sys::{PermissionState, PermissionStatus, Window};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_name = Window)]
    type FontWindow;

    #[wasm_bindgen(method, catch, js_name = queryLocalFonts)]
    fn local_fonts(this: &FontWindow, options: &Object) -> Result<Promise, JsValue>;
}

#[derive(Debug, thiserror::Error)]
#[error("{0:?}")]
pub struct FontAccessFailure(JsValue);

#[derive(Debug, thiserror::Error)]
pub enum LocalFontError {
    #[error("this browser does not expose local fonts")]
    Unsupported,
    #[error("the browser denied local font access")]
    Denied,
    #[error("could not check local font permission")]
    Permission(#[source] FontAccessFailure),
    #[error("could not query local fonts")]
    Query(#[source] FontAccessFailure),
    #[error("the browser returned an invalid local font list")]
    InvalidList,
}

fn query_error(value: JsValue) -> LocalFontError {
    if value
        .dyn_ref::<Error>()
        .is_some_and(|error| error.name() == "NotAllowedError")
    {
        LocalFontError::Denied
    } else {
        LocalFontError::Query(FontAccessFailure(value))
    }
}

fn supported(browser: &Window) -> Result<(), LocalFontError> {
    match Reflect::get(browser, &"queryLocalFonts".into())
        .map_err(query_error)?
        .is_function()
    {
        true => Ok(()),
        false => Err(LocalFontError::Unsupported),
    }
}

async fn permission(browser: &Window) -> Result<PermissionState, LocalFontError> {
    let failure = |error| LocalFontError::Permission(FontAccessFailure(error));
    let permissions = browser.navigator().permissions().map_err(failure)?;
    let descriptor = Object::new();
    Reflect::set(&descriptor, &"name".into(), &"local-fonts".into()).map_err(failure)?;
    let status: PermissionStatus = JsFuture::from(permissions.query(&descriptor).map_err(failure)?)
        .await
        .map_err(failure)?
        .unchecked_into();
    Ok(status.state())
}

fn query(browser: &Window) -> Result<Promise, LocalFontError> {
    let options = Object::new();
    let names: Array = BrowserFamilies::postscript_names()
        .map(JsValue::from)
        .collect();
    Reflect::set(&options, &"postscriptNames".into(), &names).map_err(query_error)?;
    browser
        .unchecked_ref::<FontWindow>()
        .local_fonts(&options)
        .map_err(query_error)
}

async fn families(query: Promise) -> Result<BrowserFamilies, LocalFontError> {
    let answer = JsFuture::from(query).await.map_err(query_error)?;
    if !Array::is_array(&answer) {
        return Err(LocalFontError::InvalidList);
    }
    let names = answer
        .unchecked_into::<Array>()
        .iter()
        .map(|font| {
            Reflect::get(&font, &"postscriptName".into())
                .map_err(query_error)?
                .as_string()
                .ok_or(LocalFontError::InvalidList)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(BrowserFamilies::available(&names))
}

pub(super) async fn permitted(browser: &Window) -> BrowserFamilies {
    let read = async {
        supported(browser)?;
        if permission(browser).await? != PermissionState::Granted {
            return Ok(BrowserFamilies::default());
        }
        families(query(browser)?).await
    };
    match read.await {
        Ok(families) => families,
        Err(LocalFontError::Unsupported | LocalFontError::Denied) => BrowserFamilies::default(),
        Err(error) => {
            web_sys::console::warn_1(&error.to_string().into());
            BrowserFamilies::default()
        }
    }
}

pub fn request_local_fonts(
    fonts: &SharedFonts,
) -> impl Future<Output = Result<(), LocalFontError>> + use<> {
    let fonts = fonts.clone();
    let started = web_sys::window()
        .ok_or(LocalFontError::Unsupported)
        .and_then(|browser| {
            supported(&browser)?;
            let asked = query(&browser)?;
            Ok((browser, asked))
        });
    async move {
        let (browser, asked) = started?;
        let selected = families(asked).await?;
        if permission(&browser).await? != PermissionState::Granted {
            return Err(LocalFontError::Denied);
        }
        fonts.lock().set_browser_families(selected);
        Ok(())
    }
}

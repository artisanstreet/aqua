mod source;

use std::ffi::OsString;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::OnceLock;

use windows::core::{Interface, PCWSTR};
use windows::Win32::Foundation::E_NOINTERFACE;
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory2, IDWriteFont, IDWriteFontCollection, IDWriteFontFallback,
    IDWriteFontFile, IDWriteLocalFontFileLoader, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STRETCH_CONDENSED, DWRITE_FONT_STRETCH_EXPANDED, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STYLE_OBLIQUE,
    DWRITE_FONT_WEIGHT,
};

use crate::discovery::{FaceRef, SCRIPT_SAMPLES};
use crate::{Generic, Query, Stretch, Style, Weight};

#[derive(Debug, thiserror::Error)]
pub enum DirectWriteError {
    #[error("DirectWrite could not create the shared font factory: {0}")]
    Factory(#[source] windows::core::Error),
    #[error("DirectWrite could not open the system font fallback: {0}")]
    Fallback(#[source] windows::core::Error),
    #[error("DirectWrite could not resolve family {family}: {source}")]
    Family {
        family: String,
        #[source]
        source: windows::core::Error,
    },
    #[error("the fallback span exceeds the DirectWrite text length limit: {0}")]
    Length(#[source] std::num::TryFromIntError),
    #[error("DirectWrite could not select a fallback for {family} in {locale}: {source}")]
    Map {
        family: String,
        locale: String,
        #[source]
        source: windows::core::Error,
    },
    #[error("DirectWrite could not identify the mapped face for {family} in {locale}: {source}")]
    Face {
        family: String,
        locale: String,
        #[source]
        source: windows::core::Error,
    },
    #[error("the mapped DirectWrite font {path:?} could not be opened: {source}")]
    Load {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

fn factory() -> Result<IDWriteFactory2, DirectWriteError> {
    unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.map_err(DirectWriteError::Factory)
}

fn system_fallback() -> Result<&'static IDWriteFontFallback, DirectWriteError> {
    static MAPPER: OnceLock<IDWriteFontFallback> = OnceLock::new();
    if let Some(mapper) = MAPPER.get() {
        return Ok(mapper);
    }
    let mapper =
        unsafe { factory()?.GetSystemFontFallback() }.map_err(DirectWriteError::Fallback)?;
    Ok(MAPPER.get_or_init(|| mapper))
}

fn local_path(file: &IDWriteFontFile) -> windows::core::Result<Option<PathBuf>> {
    let loader = unsafe { file.GetLoader()? };
    let local = match loader.cast::<IDWriteLocalFontFileLoader>() {
        Ok(local) => local,
        Err(error) if error.code() == E_NOINTERFACE => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut key = std::ptr::null_mut();
    let mut size = 0;
    unsafe { file.GetReferenceKey(&mut key, &mut size)? };
    let length = unsafe { local.GetFilePathLengthFromKey(key, size)? } as usize;
    let mut path = vec![0; length + 1];
    unsafe { local.GetFilePathFromKey(key, size, &mut path)? };
    Ok(Some(PathBuf::from(OsString::from_wide(&path[..length]))))
}

fn face_reference(font: &IDWriteFont) -> windows::core::Result<Option<FaceRef>> {
    let face = unsafe { font.CreateFontFace()? };
    let index = unsafe { face.GetIndex() };
    let mut count = 0;
    unsafe { face.GetFiles(&mut count, None)? };
    if count == 0 {
        return Ok(None);
    }
    let mut files: Vec<Option<IDWriteFontFile>> = vec![None; count as usize];
    unsafe { face.GetFiles(&mut count, Some(files.as_mut_ptr()))? };
    for file in files.iter().flatten() {
        if let Some(path) = local_path(file)? {
            return Ok(Some(FaceRef::Indexed { path, index }));
        }
    }
    Ok(None)
}

pub(crate) fn map_characters(
    text: &str,
    locale: &str,
    base: Query<'_>,
) -> Result<Option<FaceRef>, DirectWriteError> {
    if text.is_empty() {
        return Ok(None);
    }
    let (source, length) = source::for_text(text, locale)?;
    let family: Vec<u16> = base.family.encode_utf16().chain([0]).collect();
    let name = if base.family.is_empty() {
        PCWSTR::null()
    } else {
        PCWSTR(family.as_ptr())
    };
    let style = match base.style {
        Style::Normal => DWRITE_FONT_STYLE_NORMAL,
        Style::Italic => DWRITE_FONT_STYLE_ITALIC,
        Style::Oblique => DWRITE_FONT_STYLE_OBLIQUE,
    };
    let stretch = match base.stretch.0 {
        value if value < 1.0 => DWRITE_FONT_STRETCH_CONDENSED,
        value if value > 1.0 => DWRITE_FONT_STRETCH_EXPANDED,
        _ => DWRITE_FONT_STRETCH_NORMAL,
    };
    let mut mapped = 0;
    let mut font = None;
    let mut scale = 1.0;
    unsafe {
        system_fallback()?.MapCharacters(
            &source,
            0,
            length,
            None,
            name,
            DWRITE_FONT_WEIGHT(base.weight.0.into()),
            style,
            stretch,
            &mut mapped,
            &mut font,
            &mut scale,
        )
    }
    .map_err(|source| DirectWriteError::Map {
        family: base.family.to_owned(),
        locale: locale.to_owned(),
        source,
    })?;
    match font {
        Some(font) if mapped == length => {
            face_reference(&font).map_err(|source| DirectWriteError::Face {
                family: base.family.to_owned(),
                locale: locale.to_owned(),
                source,
            })
        }
        Some(_) | None => Ok(None),
    }
}

fn family_faces(factory: &IDWriteFactory2, family: &str) -> windows::core::Result<Vec<FaceRef>> {
    let mut collection: Option<IDWriteFontCollection> = None;
    unsafe { factory.GetSystemFontCollection(&mut collection, false)? };
    let Some(collection) = collection else {
        return Ok(Vec::new());
    };
    let wide: Vec<u16> = family.encode_utf16().chain([0]).collect();
    let mut index = 0;
    let mut exists = windows::core::BOOL(0);
    unsafe { collection.FindFamilyName(PCWSTR(wide.as_ptr()), &mut index, &mut exists)? };
    if !exists.as_bool() {
        return Ok(Vec::new());
    }
    let family = unsafe { collection.GetFontFamily(index)? };
    let mut faces = Vec::new();
    for i in 0..unsafe { family.GetFontCount() } {
        let font = unsafe { family.GetFont(i)? };
        faces.extend(face_reference(&font)?);
    }
    Ok(faces)
}

pub(crate) fn family_files(family: &str) -> Result<Vec<PathBuf>, DirectWriteError> {
    let faces = family_faces(&factory()?, family).map_err(|source| DirectWriteError::Family {
        family: family.to_owned(),
        source,
    })?;
    let mut files: Vec<_> = faces.into_iter().map(FaceRef::into_path).collect();
    files.sort();
    files.dedup();
    Ok(files)
}

pub(crate) fn generic_lead_faces(
    generic: Generic,
    locale: &str,
) -> Result<Vec<FaceRef>, DirectWriteError> {
    let (family, sample) = match generic {
        Generic::SansSerif => ("Segoe UI", "A"),
        Generic::Serif => ("Times New Roman", "A"),
        Generic::Monospace => ("Consolas", "0"),
        Generic::Cursive => ("Segoe Script", "A"),
        Generic::Fantasy => ("Impact", "A"),
        Generic::Emoji => ("", "😀"),
    };
    let query = Query {
        family,
        weight: Weight(400),
        stretch: Stretch::NORMAL,
        style: Style::Normal,
    };
    let lead = map_characters(sample, locale, query)?;
    match lead {
        Some(lead) if !family.is_empty() => {
            let mut files = vec![lead];
            for face in
                family_faces(&factory()?, family).map_err(|source| DirectWriteError::Family {
                    family: family.to_owned(),
                    source,
                })?
            {
                if !files.contains(&face) {
                    files.push(face);
                }
            }
            Ok(files)
        }
        Some(lead) => Ok(vec![lead]),
        None => Ok(Vec::new()),
    }
}

pub(crate) fn sorted() -> Result<Vec<(Generic, Vec<FaceRef>)>, DirectWriteError> {
    let locale = crate::system_locale();
    let query = Query {
        family: "",
        weight: Weight(400),
        stretch: Stretch::NORMAL,
        style: Style::Normal,
    };
    let mut scripts = Vec::new();
    for sample in SCRIPT_SAMPLES {
        if let Some(face) = map_characters(sample.encode_utf8(&mut [0; 4]), &locale, query)?
            && !scripts.contains(&face)
        {
            scripts.push(face);
        }
    }
    Generic::ALL
        .into_iter()
        .map(|generic| {
            let mut faces = generic_lead_faces(generic, &locale)?;
            if generic != Generic::Emoji {
                faces.extend_from_slice(&scripts);
            }
            Ok((generic, faces))
        })
        .collect()
}

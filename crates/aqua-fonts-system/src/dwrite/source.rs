use windows::core::{implement, OutRef, Result};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteNumberSubstitution, IDWriteTextAnalysisSource, IDWriteTextAnalysisSource_Impl,
    DWRITE_READING_DIRECTION, DWRITE_READING_DIRECTION_LEFT_TO_RIGHT,
};

#[implement(IDWriteTextAnalysisSource)]
struct TextSource {
    text: Vec<u16>,
    locale: Vec<u16>,
    length: u32,
}

pub(super) fn for_text(
    text: &str,
    locale: &str,
) -> std::result::Result<(IDWriteTextAnalysisSource, u32), super::DirectWriteError> {
    let text: Vec<u16> = text.encode_utf16().collect();
    let length = u32::try_from(text.len()).map_err(super::DirectWriteError::Length)?;
    let source = TextSource {
        text,
        locale: locale.encode_utf16().chain([0]).collect(),
        length,
    };
    Ok((source.into(), length))
}

impl IDWriteTextAnalysisSource_Impl for TextSource_Impl {
    fn GetTextAtPosition(
        &self,
        position: u32,
        text: *mut *mut u16,
        length: *mut u32,
    ) -> Result<()> {
        let count = self.length.saturating_sub(position);
        unsafe {
            *text = if count == 0 {
                std::ptr::null_mut()
            } else {
                self.text.as_ptr().add(position as usize).cast_mut()
            };
            *length = count;
        }
        Ok(())
    }

    fn GetTextBeforePosition(
        &self,
        position: u32,
        text: *mut *mut u16,
        length: *mut u32,
    ) -> Result<()> {
        let count = position.min(self.length);
        unsafe {
            *text = if count == 0 {
                std::ptr::null_mut()
            } else {
                self.text.as_ptr().cast_mut()
            };
            *length = count;
        }
        Ok(())
    }

    fn GetParagraphReadingDirection(&self) -> DWRITE_READING_DIRECTION {
        DWRITE_READING_DIRECTION_LEFT_TO_RIGHT
    }

    fn GetLocaleName(&self, position: u32, length: *mut u32, locale: *mut *mut u16) -> Result<()> {
        unsafe {
            *length = self.length.saturating_sub(position);
            *locale = self.locale.as_ptr().cast_mut();
        }
        Ok(())
    }

    fn GetNumberSubstitution(
        &self,
        position: u32,
        length: *mut u32,
        substitution: OutRef<IDWriteNumberSubstitution>,
    ) -> Result<()> {
        unsafe { *length = self.length.saturating_sub(position) };
        substitution.write(None)
    }
}

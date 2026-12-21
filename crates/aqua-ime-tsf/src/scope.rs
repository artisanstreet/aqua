use aqua_core::TextPurpose;
use aqua_protocol::ImeTraits;
use std::mem::ManuallyDrop;
use windows::core::{implement, Error, Interface, Result, BSTR};
use windows::Win32::Foundation::{E_NOTIMPL, E_OUTOFMEMORY};
use windows::Win32::System::Com::CoTaskMemAlloc;
use windows::Win32::System::Variant::{
    VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_I4, VT_UNKNOWN,
};
use windows::Win32::UI::TextServices::{
    ITfInputScope, ITfInputScope_Impl, InputScope, IS_DEFAULT, IS_DIGITS,
    IS_EMAIL_SMTPEMAILADDRESS, IS_LOGINNAME, IS_PASSWORD, IS_TELEPHONE_FULLTELEPHONENUMBER,
    IS_TEXT, IS_URL, TS_SD_TKBAUTOCORRECTENABLE, TS_SD_TKBPREDICTIONENABLE, TS_SS_NOHIDDENTEXT,
    TS_SS_TKBAUTOCORRECTENABLE, TS_SS_TKBPREDICTIONENABLE, TS_STATUS,
};

pub(crate) fn scopes(traits: ImeTraits) -> Vec<InputScope> {
    vec![match traits.purpose {
        TextPurpose::Plain => IS_DEFAULT,
        TextPurpose::Prose => IS_TEXT,
        TextPurpose::Email => IS_EMAIL_SMTPEMAILADDRESS,
        TextPurpose::Username => IS_LOGINNAME,
        TextPurpose::Phone => IS_TELEPHONE_FULLTELEPHONENUMBER,
        TextPurpose::OneTimeCode => IS_DIGITS,
        TextPurpose::Password => IS_PASSWORD,
        TextPurpose::Url => IS_URL,
    }]
}

pub(crate) fn status(traits: ImeTraits) -> TS_STATUS {
    match traits.purpose {
        TextPurpose::Prose => TS_STATUS {
            dwDynamicFlags: TS_SD_TKBAUTOCORRECTENABLE | TS_SD_TKBPREDICTIONENABLE,
            dwStaticFlags: TS_SS_NOHIDDENTEXT
                | TS_SS_TKBAUTOCORRECTENABLE
                | TS_SS_TKBPREDICTIONENABLE,
        },
        TextPurpose::Plain
        | TextPurpose::Email
        | TextPurpose::Username
        | TextPurpose::Phone
        | TextPurpose::OneTimeCode
        | TextPurpose::Password
        | TextPurpose::Url => TS_STATUS {
            dwDynamicFlags: 0,
            dwStaticFlags: TS_SS_NOHIDDENTEXT,
        },
    }
}

#[implement(ITfInputScope)]
pub(crate) struct Scopes {
    scopes: Vec<InputScope>,
}

impl Scopes {
    pub(crate) fn of(traits: ImeTraits) -> ITfInputScope {
        Scopes {
            scopes: scopes(traits),
        }
        .into()
    }
}

impl ITfInputScope_Impl for Scopes_Impl {
    fn GetInputScopes(&self, scopes: *mut *mut InputScope, count: *mut u32) -> Result<()> {
        let bytes = std::mem::size_of::<InputScope>() * self.scopes.len();
        let buffer = unsafe { CoTaskMemAlloc(bytes) }.cast::<InputScope>();
        if buffer.is_null() {
            return Err(Error::from_hresult(E_OUTOFMEMORY));
        }
        unsafe {
            std::ptr::copy_nonoverlapping(self.scopes.as_ptr(), buffer, self.scopes.len());
            *scopes = buffer;
            *count = u32::try_from(self.scopes.len())
                .expect("invariant: a field declares a handful of input scopes");
        }
        Ok(())
    }

    fn GetPhrase(&self, _phrases: *mut *mut BSTR, _count: *mut u32) -> Result<()> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn GetRegularExpression(&self) -> Result<BSTR> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn GetSRGS(&self) -> Result<BSTR> {
        Err(Error::from_hresult(E_NOTIMPL))
    }

    fn GetXML(&self) -> Result<BSTR> {
        Err(Error::from_hresult(E_NOTIMPL))
    }
}

fn variant(vt: windows::Win32::System::Variant::VARENUM, value: VARIANT_0_0_0) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: value,
            }),
        },
    }
}

pub(crate) fn unknown_variant(scope: ITfInputScope) -> VARIANT {
    let unknown: windows::core::IUnknown = scope
        .cast()
        .expect("invariant: every COM object is an IUnknown");
    variant(
        VT_UNKNOWN,
        VARIANT_0_0_0 {
            punkVal: ManuallyDrop::new(Some(unknown)),
        },
    )
}

pub(crate) fn int_variant(value: i32) -> VARIANT {
    variant(VT_I4, VARIANT_0_0_0 { lVal: value })
}

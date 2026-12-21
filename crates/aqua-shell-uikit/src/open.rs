use std::path::Path;

use aqua_shell::open::{Destination, ExternalTarget};
use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{MainThreadMarker, NSArray, NSDictionary, NSString, NSURL};
use objc2_ui_kit::{UIActivityViewController, UIApplication};

pub use aqua_shell::open::OpenError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenTarget(ExternalTarget);

impl OpenTarget {
    pub fn url(input: &str) -> Result<Self, OpenError> {
        ExternalTarget::url(input).map(Self)
    }

    pub fn path(path: &Path) -> Result<Self, OpenError> {
        ExternalTarget::path(path).map(Self)
    }

    pub fn reveal(_path: &Path) -> Result<Self, OpenError> {
        Err(OpenError::Unsupported(
            "iOS cannot reveal files in another app",
        ))
    }

    pub fn execute(&self) -> Result<(), OpenError> {
        match self.0.destination() {
            Destination::Url(url) => open_url(url),
            Destination::Path(path) => share(path.to_path_buf()),
            Destination::Reveal(_) => {
                unreachable!("OpenTarget::reveal never constructs a target on iOS")
            }
        }
    }
}

fn open_url(address: &url::Url) -> Result<(), OpenError> {
    dispatch2::run_on_main(|mtm| {
        let scheme = address.scheme();
        let probe = NSURL::URLWithString(&NSString::from_str(&format!("{scheme}:")))
            .ok_or(OpenError::InvalidUrl)?;
        let app = UIApplication::sharedApplication(mtm);
        if !app.canOpenURL(&probe) {
            return Err(OpenError::UnsupportedScheme(scheme.to_owned()));
        }
        let url = NSURL::URLWithString(&NSString::from_str(address.as_str()))
            .ok_or(OpenError::InvalidUrl)?;
        let scheme = scheme.to_owned();
        let opened = RcBlock::new(move |opened: Bool| {
            if !opened.as_bool() {
                eprintln!("aqua: iOS declined to open the {scheme} URL");
            }
        });
        unsafe {
            app.openURL_options_completionHandler(&url, &NSDictionary::new(), Some(&opened));
        }
        Ok(())
    })
}

fn share(path: std::path::PathBuf) -> Result<(), OpenError> {
    NSURL::from_file_path(&path).ok_or(OpenError::InvalidPath)?;
    dispatch2::DispatchQueue::main().exec_async(move || {
        let mtm: MainThreadMarker = crate::window::marker();
        let url = NSURL::from_file_path(&path)
            .expect("invariant: the path made a file URL before it was queued");
        let items = NSArray::from_slice(&[&*url as &objc2::runtime::AnyObject]);
        let sheet = unsafe {
            UIActivityViewController::initWithActivityItems_applicationActivities(
                mtm.alloc(),
                &items,
                None,
            )
        };
        crate::controller::present(mtm, &sheet);
    });
    Ok(())
}

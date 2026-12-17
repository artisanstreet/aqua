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

    pub fn reveal(path: &Path) -> Result<Self, OpenError> {
        ExternalTarget::reveal(path).map(Self)
    }

    pub fn execute(&self) -> Result<(), OpenError> {
        match self.0.destination() {
            Destination::Url(url) => open_url(url.as_str().to_owned()),
            Destination::Path(path) | Destination::Reveal(path) => share(path.to_path_buf()),
        }
    }
}

fn open_url(address: String) -> Result<(), OpenError> {
    let parsed =
        NSURL::URLWithString(&NSString::from_str(&address)).ok_or(OpenError::InvalidUrl)?;
    drop(parsed);
    dispatch2::DispatchQueue::main().exec_async(move || {
        let mtm = crate::window::marker();
        let url = NSURL::URLWithString(&NSString::from_str(&address))
            .expect("invariant: the address parsed before it was queued");
        let scheme = url
            .scheme()
            .map_or_else(String::new, |scheme| scheme.to_string());
        let opened = RcBlock::new(move |opened: Bool| {
            if !opened.as_bool() {
                eprintln!("aqua: iOS found no app to open the {scheme} URL");
            }
        });
        unsafe {
            UIApplication::sharedApplication(mtm).openURL_options_completionHandler(
                &url,
                &NSDictionary::new(),
                Some(&opened),
            );
        }
    });
    Ok(())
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

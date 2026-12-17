use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use aqua_protocol::{DialogKind, DialogSpec};
use aqua_shell::ShellError;
use block2::RcBlock;
use objc2::rc::Allocated;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{
    define_class, extern_class, extern_methods, extern_protocol, msg_send, AnyThread, DefinedClass,
    MainThreadOnly,
};
use objc2_foundation::{
    MainThreadMarker, NSArray, NSError, NSItemProvider, NSObject, NSObjectProtocol, NSString, NSURL,
};
use objc2_photos_ui::{
    PHPickerConfiguration, PHPickerConfigurationAssetRepresentationMode, PHPickerFilter,
    PHPickerResult,
};
use objc2_ui_kit::{UIResponder, UIViewController};
use objc2_uniform_type_identifiers::UTType;

use super::{content_types, Answer};

#[link(name = "PhotosUI", kind = "framework")]
unsafe extern "C" {}

extern_class!(
    #[unsafe(super(UIViewController, UIResponder, NSObject))]
    #[thread_kind = MainThreadOnly]
    struct PHPickerViewController;
);

impl PHPickerViewController {
    extern_methods!(
        #[unsafe(method(initWithConfiguration:))]
        #[unsafe(method_family = init)]
        unsafe fn with_configuration(
            this: Allocated<Self>,
            configuration: &PHPickerConfiguration,
        ) -> Retained<Self>;

        #[unsafe(method(setDelegate:))]
        #[unsafe(method_family = none)]
        unsafe fn set_delegate(
            &self,
            delegate: Option<&ProtocolObject<dyn PHPickerViewControllerDelegate>>,
        );
    );
}

extern_protocol!(
    unsafe trait PHPickerViewControllerDelegate: NSObjectProtocol + MainThreadOnly {
        #[unsafe(method(picker:didFinishPicking:))]
        #[unsafe(method_family = none)]
        unsafe fn picked(&self, picker: &PHPickerViewController, results: &NSArray<PHPickerResult>);
    }
);

struct Request {
    answer: Answer,
    accepted: Vec<Retained<UTType>>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaPhotoPickerDelegate"]
    #[ivars = Request]
    struct PhotoDelegate;

    unsafe impl NSObjectProtocol for PhotoDelegate {}

    unsafe impl PHPickerViewControllerDelegate for PhotoDelegate {
        #[unsafe(method(picker:didFinishPicking:))]
        fn finished(&self, picker: &PHPickerViewController, results: &NSArray<PHPickerResult>) {
            picker.dismissViewControllerAnimated_completion(true, None);
            let Request { answer, accepted } = self.ivars();
            load(results, accepted, answer);
            OPEN.with_borrow_mut(|open| open.remove(&identity(picker)));
        }
    }
);

thread_local! {
    static OPEN: RefCell<HashMap<usize, Retained<PhotoDelegate>>> = RefCell::new(HashMap::new());
}

fn identity(picker: &PHPickerViewController) -> usize {
    std::ptr::from_ref(picker).addr()
}

struct Loading {
    pictures: Vec<Option<PathBuf>>,
    answer: Answer,
}

impl Loading {
    fn arrived(&mut self, index: usize, picture: Result<PathBuf, ShellError>) {
        match picture {
            Ok(path) => {
                self.pictures[index] = Some(path);
                if let Some(paths) = self.pictures.iter().cloned().collect() {
                    self.answer.give(Ok(paths));
                }
            }
            Err(error) => self.answer.give(Err(error)),
        }
    }
}

fn load(results: &NSArray<PHPickerResult>, accepted: &[Retained<UTType>], answer: &Answer) {
    if results.is_empty() {
        answer.give(Ok(Vec::new()));
        return;
    }
    let loading = Arc::new(Mutex::new(Loading {
        pictures: vec![None; results.len()],
        answer: answer.clone(),
    }));
    for (index, result) in results.iter().enumerate() {
        let provider = unsafe { result.itemProvider() };
        let Some(kind) = representation(&provider, accepted) else {
            arrived(
                &loading,
                index,
                Err(ShellError::Dialog(
                    "the photo has no supported image format".into(),
                )),
            );
            continue;
        };
        let loading = loading.clone();
        let loaded = RcBlock::new(move |url: *mut NSURL, error: *mut NSError| {
            let (url, error) = unsafe { (url.as_ref(), error.as_ref()) };
            arrived(&loading, index, keep(url, error));
        });
        unsafe {
            provider.loadFileRepresentationForTypeIdentifier_completionHandler(&kind, &loaded)
        };
    }
}

fn arrived(loading: &Mutex<Loading>, index: usize, picture: Result<PathBuf, ShellError>) {
    loading
        .lock()
        .expect("invariant: photo loading never panics while holding the lock")
        .arrived(index, picture);
}

fn representation(
    provider: &NSItemProvider,
    accepted: &[Retained<UTType>],
) -> Option<Retained<NSString>> {
    provider.registeredTypeIdentifiers().iter().find(|name| {
        UTType::typeWithIdentifier(name).is_some_and(|kind| {
            accepted
                .iter()
                .any(|accepted| kind.conformsToType(accepted))
        })
    })
}

fn keep(url: Option<&NSURL>, error: Option<&NSError>) -> Result<PathBuf, ShellError> {
    let loaded = url.and_then(NSURL::to_file_path).ok_or_else(|| {
        ShellError::Dialog(match error {
            Some(error) => format!("loading the photo failed: {}", error.localizedDescription()),
            None => "the photo arrived without a file".into(),
        })
    })?;
    let name = loaded
        .file_name()
        .ok_or_else(|| ShellError::Dialog("the photo file has no name".into()))?;
    let kept = std::env::temp_dir().join(name);
    std::fs::copy(&loaded, &kept)
        .map_err(|error| ShellError::Dialog(format!("keeping the photo failed: {error}")))?;
    Ok(kept)
}

pub(super) fn browse(mtm: MainThreadMarker, spec: &DialogSpec, answer: Answer) {
    let configuration = unsafe { PHPickerConfiguration::init(PHPickerConfiguration::alloc()) };
    unsafe {
        configuration.setFilter(Some(&PHPickerFilter::imagesFilter()));
        configuration.setPreferredAssetRepresentationMode(
            PHPickerConfigurationAssetRepresentationMode::Compatible,
        );
        configuration.setSelectionLimit(match spec.kind {
            DialogKind::OpenFile { multiple: true } => 0,
            DialogKind::OpenFile { multiple: false }
            | DialogKind::PickFolder
            | DialogKind::SaveFile { .. } => 1,
        });
    }
    let picker = unsafe {
        PHPickerViewController::with_configuration(
            PHPickerViewController::alloc(mtm),
            &configuration,
        )
    };
    let request = Request {
        answer,
        accepted: content_types(spec),
    };
    let delegate = PhotoDelegate::alloc(mtm).set_ivars(request);
    let delegate: Retained<PhotoDelegate> = unsafe { msg_send![super(delegate), init] };
    unsafe { picker.set_delegate(Some(ProtocolObject::from_ref(&*delegate))) };
    OPEN.with_borrow_mut(|open| open.insert(identity(&picker), delegate));
    crate::controller::present(mtm, &picker);
}

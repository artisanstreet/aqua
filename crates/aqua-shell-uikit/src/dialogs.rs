mod photos;

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};

use aqua_protocol::{DialogKind, DialogSpec};
use aqua_shell::ShellError;
use aqua_shell_apple::looping::Waker;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{define_class, msg_send, DefinedClass, MainThreadOnly};
use objc2_foundation::{MainThreadMarker, NSArray, NSObject, NSObjectProtocol, NSString, NSURL};
use objc2_ui_kit::{
    UIAlertAction, UIAlertActionStyle, UIAlertController, UIAlertControllerStyle,
    UIDocumentPickerDelegate, UIDocumentPickerViewController,
};
use objc2_uniform_type_identifiers::{UTType, UTTypeFolder, UTTypeImage, UTTypeItem};

use crate::window::Window;

pub type DialogResult = Result<Vec<PathBuf>, ShellError>;

pub struct DialogJob {
    receiver: Receiver<DialogResult>,
}

impl DialogJob {
    pub fn poll(&self) -> Option<DialogResult> {
        match self.receiver.try_recv() {
            Ok(result) => Some(result),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err(ShellError::Dialog(
                "the document picker ended without a result".into(),
            ))),
        }
    }
}

#[derive(Clone)]
struct Answer {
    sender: Sender<DialogResult>,
    waker: Waker,
}

impl Answer {
    fn give(&self, result: DialogResult) {
        if self.sender.send(result).is_ok() {
            self.waker.wake();
        }
    }
}

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "AquaDocumentPickerDelegate"]
    #[ivars = Answer]
    struct PickerDelegate;

    unsafe impl NSObjectProtocol for PickerDelegate {}

    unsafe impl UIDocumentPickerDelegate for PickerDelegate {
        #[unsafe(method(documentPicker:didPickDocumentsAtURLs:))]
        fn picked(&self, picker: &UIDocumentPickerViewController, urls: &NSArray<NSURL>) {
            keep_access(urls);
            self.answer(
                picker,
                urls.iter().filter_map(|url| url.to_file_path()).collect(),
            );
        }

        #[unsafe(method(documentPickerWasCancelled:))]
        fn cancelled(&self, picker: &UIDocumentPickerViewController) {
            self.answer(picker, Vec::new());
        }
    }
);

thread_local! {
    static OPEN: RefCell<HashMap<usize, Retained<PickerDelegate>>> = RefCell::new(HashMap::new());
    static GRANTED: RefCell<Vec<Retained<NSURL>>> = const { RefCell::new(Vec::new()) };
}

fn keep_access(urls: &NSArray<NSURL>) {
    let granted = urls
        .iter()
        .filter(|url| unsafe { url.startAccessingSecurityScopedResource() });
    GRANTED.with_borrow_mut(|kept| kept.extend(granted));
}

fn release_access() {
    for url in GRANTED.take() {
        unsafe { url.stopAccessingSecurityScopedResource() };
    }
}

fn identity(picker: &UIDocumentPickerViewController) -> usize {
    std::ptr::from_ref(picker).addr()
}

impl PickerDelegate {
    fn new(mtm: MainThreadMarker, answer: Answer) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(answer);
        unsafe { msg_send![super(this), init] }
    }

    fn answer(&self, picker: &UIDocumentPickerViewController, chosen: Vec<PathBuf>) {
        self.ivars().give(Ok(chosen));
        OPEN.with_borrow_mut(|open| open.remove(&identity(picker)));
    }
}

fn content_types(spec: &DialogSpec) -> Vec<Retained<UTType>> {
    let named: Vec<Retained<UTType>> = spec
        .filters
        .iter()
        .flat_map(|filter| filter.extensions.iter())
        .map(|extension| extension.trim_start_matches('.'))
        .filter(|extension| !extension.is_empty() && *extension != "*")
        .filter_map(|extension| UTType::typeWithFilenameExtension(&NSString::from_str(extension)))
        .collect();
    match named.is_empty() {
        true => vec![objc2::Message::retain(unsafe { UTTypeItem })],
        false => named,
    }
}

fn exported(suggested_name: &str) -> Result<PathBuf, ShellError> {
    let name = std::path::Path::new(suggested_name)
        .file_name()
        .ok_or_else(|| ShellError::Dialog("the suggested file name is empty".into()))?;
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, []).map_err(|error| {
        ShellError::Dialog(format!("reserving the exported file failed: {error}"))
    })?;
    Ok(path)
}

fn picker(
    mtm: MainThreadMarker,
    spec: &DialogSpec,
) -> Result<Retained<UIDocumentPickerViewController>, ShellError> {
    let allocated = UIDocumentPickerViewController::alloc(mtm);
    Ok(match &spec.kind {
        DialogKind::OpenFile { multiple } => {
            let types = NSArray::from_retained_slice(&content_types(spec));
            let picker = UIDocumentPickerViewController::initForOpeningContentTypes_asCopy(
                allocated, &types, true,
            );
            picker.setAllowsMultipleSelection(*multiple);
            picker
        }
        DialogKind::PickFolder => UIDocumentPickerViewController::initForOpeningContentTypes(
            allocated,
            &NSArray::from_slice(&[unsafe { UTTypeFolder }]),
        ),
        DialogKind::SaveFile { suggested_name } => {
            let path = exported(suggested_name)?;
            let url = NSURL::from_file_path(&path)
                .ok_or_else(|| ShellError::Dialog("the exported file has no file URL".into()))?;
            UIDocumentPickerViewController::initForExportingURLs(
                allocated,
                &NSArray::from_retained_slice(&[url]),
            )
        }
    })
}

fn browse_files(
    mtm: MainThreadMarker,
    spec: &DialogSpec,
    answer: Answer,
) -> Result<(), ShellError> {
    let picker = picker(mtm, spec)?;
    let delegate = PickerDelegate::new(mtm, answer);
    picker.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
    OPEN.with_borrow_mut(|open| open.insert(identity(&picker), delegate));
    crate::controller::present(mtm, &picker);
    Ok(())
}

fn wants_pictures(spec: &DialogSpec) -> bool {
    matches!(spec.kind, DialogKind::OpenFile { .. })
        && content_types(spec)
            .iter()
            .all(|kind| kind.conformsToType(unsafe { UTTypeImage }))
}

fn choose_source(mtm: MainThreadMarker, spec: &DialogSpec, answer: Answer) {
    let sheet = UIAlertController::alertControllerWithTitle_message_preferredStyle(
        (!spec.title.is_empty())
            .then(|| NSString::from_str(&spec.title))
            .as_deref(),
        None,
        UIAlertControllerStyle::ActionSheet,
        mtm,
    );
    let offer = |title: &str, style: UIAlertActionStyle, chosen: Box<dyn Fn()>| {
        let chosen = RcBlock::new(move |_action: NonNull<UIAlertAction>| chosen());
        sheet.addAction(&UIAlertAction::actionWithTitle_style_handler(
            Some(&NSString::from_str(title)),
            style,
            Some(&chosen),
            mtm,
        ));
    };
    let (photo_spec, photo_answer) = (spec.clone(), answer.clone());
    offer(
        "Photo Library",
        UIAlertActionStyle::Default,
        Box::new(move || photos::browse(mtm, &photo_spec, photo_answer.clone())),
    );
    let (file_spec, file_answer) = (spec.clone(), answer.clone());
    offer(
        "Choose File",
        UIAlertActionStyle::Default,
        Box::new(move || {
            if let Err(error) = browse_files(mtm, &file_spec, file_answer.clone()) {
                file_answer.give(Err(error));
            }
        }),
    );
    offer(
        "Cancel",
        UIAlertActionStyle::Cancel,
        Box::new(move || answer.give(Ok(Vec::new()))),
    );
    crate::controller::present(mtm, &sheet);
}

pub fn open(
    spec: &DialogSpec,
    _owner: Option<Window>,
    waker: Waker,
) -> Result<DialogJob, ShellError> {
    let mtm = MainThreadMarker::new().expect("invariant: document pickers open on the main thread");
    release_access();
    let (sender, receiver) = channel();
    let answer = Answer { sender, waker };
    match wants_pictures(spec) {
        true => choose_source(mtm, spec, answer),
        false => browse_files(mtm, spec, answer)?,
    }
    Ok(DialogJob { receiver })
}

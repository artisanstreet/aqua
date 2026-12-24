use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use aqua_core::Point;
use aqua_shell::{FileDrag, ShellEvent};
use aqua_shell_apple::looping::{callback_done, emit};
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_foundation::{NSError, NSFileManager, NSItemProvider, NSString, NSURL, NSUUID};
use objc2_ui_kit::{UIDragDropSession, UIDropSession};
use objc2_uniform_type_identifiers::{
    UTType, UTTypeAudiovisualContent, UTTypeData, UTTypeFileURL, UTTypeFolder, UTTypeImage,
    UTTypeURL,
};

use crate::model::drop::{file_index, Gathering, Representation};
use crate::view::AquaView;

#[derive(Debug, thiserror::Error)]
enum DropError {
    #[error("loading the dropped file failed: {0}")]
    Load(String),
    #[error("the dropped item arrived without a file")]
    NoFile,
    #[error("creating a folder for the dropped file failed")]
    Folder(#[source] std::io::Error),
    #[error("keeping the dropped file failed: {0}")]
    Keep(String),
}

type Session = ProtocolObject<dyn UIDropSession>;

struct File {
    provider: Retained<NSItemProvider>,
    identifier: Retained<NSString>,
}

fn classify(kind: &UTType) -> Option<Representation> {
    unsafe {
        [
            (UTTypeFileURL, Representation::FileUrl),
            (UTTypeURL, Representation::Link),
            (UTTypeImage, Representation::Media),
            (UTTypeAudiovisualContent, Representation::Media),
            (UTTypeFolder, Representation::Folder),
            (UTTypeData, Representation::Data),
        ]
    }
    .into_iter()
    .find_map(|(parent, representation)| kind.conformsToType(parent).then_some(representation))
}

fn offered(provider: Retained<NSItemProvider>) -> Option<File> {
    let (names, kinds): (Vec<_>, Vec<_>) = provider
        .registeredTypeIdentifiers()
        .iter()
        .filter_map(|name| {
            let kind = UTType::typeWithIdentifier(&name)?;
            Some((name, classify(&kind)?))
        })
        .unzip();
    let index = file_index(&kinds, provider.suggestedName().is_some())?;
    Some(File {
        provider,
        identifier: names[index].clone(),
    })
}

fn files(session: &Session) -> Vec<File> {
    session
        .items()
        .iter()
        .filter_map(|item| offered(item.itemProvider()))
        .collect()
}

fn position(view: &AquaView, session: &Session) -> Point {
    let at = session.locationInView(view);
    Point::new(at.x as f32, at.y as f32)
}

pub(crate) fn accepts(session: &Session) -> bool {
    !files(session).is_empty()
}

pub(crate) fn entered(view: &AquaView, session: &Session) {
    emit(
        view.id(),
        ShellEvent::FileDrag(FileDrag::Enter {
            paths: Vec::new(),
            position: position(view, session),
        }),
    );
}

pub(crate) fn moved(view: &AquaView, session: &Session) {
    emit(
        view.id(),
        ShellEvent::FileDrag(FileDrag::Over {
            position: position(view, session),
        }),
    );
}

pub(crate) fn left(view: &AquaView) {
    emit(view.id(), ShellEvent::FileDrag(FileDrag::Leave));
}

pub(crate) fn dropped(view: &AquaView, session: &Session) {
    let id = view.id();
    let files = files(session);
    if files.is_empty() {
        left(view);
        return;
    }
    let gathering = Arc::new(Mutex::new(Gathering::new(
        position(view, session),
        files.len(),
    )));
    for (index, provider) in files.iter().enumerate() {
        let gathering = gathering.clone();
        load(provider, move |file| {
            let file = match file {
                Ok(path) => Some(path),
                Err(error) => {
                    eprintln!("aqua: window {id:?}, dropped item {index}: {error}");
                    None
                }
            };
            let finished = gathering
                .lock()
                .expect("invariant: gathering a drop never panics while holding the lock")
                .arrived(index, file);
            if let Some(drag) = finished {
                dispatch2::DispatchQueue::main().exec_async(move || {
                    emit(id, ShellEvent::FileDrag(drag));
                    callback_done();
                });
            }
        });
    }
}

fn load(file: &File, done: impl Fn(Result<PathBuf, DropError>) + Send + Sync + 'static) {
    let loaded = RcBlock::new(move |url: *mut NSURL, error: *mut NSError| {
        let (url, error) = unsafe { (url.as_ref(), error.as_ref()) };
        done(keep(url, error));
    });
    unsafe {
        file.provider
            .loadFileRepresentationForTypeIdentifier_completionHandler(&file.identifier, &loaded)
    };
}

fn keep(url: Option<&NSURL>, error: Option<&NSError>) -> Result<PathBuf, DropError> {
    let loaded = url
        .and_then(NSURL::to_file_path)
        .ok_or_else(|| match error {
            Some(error) => DropError::Load(error.localizedDescription().to_string()),
            None => DropError::NoFile,
        })?;
    let name = loaded.file_name().ok_or(DropError::NoFile)?;
    let folder = std::env::temp_dir()
        .join("aqua-drops")
        .join(NSUUID::UUID().UUIDString().to_string());
    std::fs::create_dir_all(&folder).map_err(DropError::Folder)?;
    let kept = folder.join(name);
    let from = NSURL::from_file_path(&loaded).ok_or(DropError::NoFile)?;
    let to = NSURL::from_file_path(&kept).ok_or(DropError::NoFile)?;
    NSFileManager::defaultManager()
        .copyItemAtURL_toURL_error(&from, &to)
        .map_err(|error| DropError::Keep(error.localizedDescription().to_string()))?;
    Ok(kept)
}

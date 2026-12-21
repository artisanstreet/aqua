use std::path::{Path, PathBuf};

use aqua_protocol::DialogSpec;

use super::{DialogService, FileDialog, FileDialogError, Selection, Settle};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved,
    Downloaded,
    Dismissed,
}

#[derive(Clone)]
pub struct PickedFile {
    name: String,
    handle: system::Handle,
    settle: Settle,
}

pub enum PickedFolder {
    Directory(PathBuf),
    Listing {
        name: String,
        files: Vec<PickedFile>,
    },
}

type Opened = Box<dyn FnOnce(Result<Vec<PickedFile>, FileDialogError>)>;
type Saved = Box<dyn FnOnce(Result<SaveOutcome, FileDialogError>)>;
type Folder = Box<dyn FnOnce(Result<Option<PickedFolder>, FileDialogError>)>;
type Contents = Box<dyn FnOnce(Result<Vec<u8>, FileDialogError>)>;

impl PickedFile {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn path(&self) -> Option<&Path> {
        self.handle.path()
    }

    pub fn read(self, callback: impl FnOnce(Result<Vec<u8>, FileDialogError>) + 'static) {
        system::read(self, Box::new(callback));
    }
}

impl DialogService {
    pub fn open_files(
        self,
        dialog: FileDialog,
        callback: impl FnOnce(Result<Vec<PickedFile>, FileDialogError>) + 'static,
    ) {
        system::open(self, dialog.0, Box::new(callback));
    }

    pub fn save_file(
        self,
        dialog: FileDialog,
        name: impl Into<String>,
        contents: Vec<u8>,
        callback: impl FnOnce(Result<SaveOutcome, FileDialogError>) + 'static,
    ) {
        system::save(self, dialog.0, name.into(), contents, Box::new(callback));
    }

    pub fn pick_folder(
        self,
        dialog: FileDialog,
        callback: impl FnOnce(Result<Option<PickedFolder>, FileDialogError>) + 'static,
    ) {
        system::folder(self, dialog.0, Box::new(callback));
    }
}

pub(super) fn pick_paths(service: DialogService, spec: DialogSpec, callback: Selection) {
    system::paths(service, spec, callback);
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
mod system {
    use std::path::{Path, PathBuf};

    use aqua_protocol::{DialogKind, DialogSpec};

    use super::{
        Contents, DialogService, FileDialogError, Folder, Opened, PickedFile, PickedFolder,
        SaveOutcome, Saved, Selection, Settle,
    };

    #[derive(Clone)]
    pub(super) struct Handle(PathBuf);

    impl Handle {
        pub(super) fn path(&self) -> Option<&Path> {
            Some(&self.0)
        }
    }

    impl PickedFile {
        pub(in crate::services) fn at_path(path: PathBuf, settle: Settle) -> Self {
            Self {
                name: path.file_name().map_or_else(
                    || path.to_string_lossy().into_owned(),
                    |name| name.to_string_lossy().into_owned(),
                ),
                handle: Handle(path),
                settle,
            }
        }
    }

    pub(super) fn paths(service: DialogService, spec: DialogSpec, callback: Selection) {
        let requests = service.0.get();
        let mut requests = requests.borrow_mut();
        requests.queued.push_back((spec, callback));
        requests.wake();
    }

    pub(super) fn read(file: PickedFile, callback: Contents) {
        let result = std::fs::read(&file.handle.0).map_err(|error| FileDialogError::Read {
            name: file.name,
            reason: error.to_string(),
        });
        file.settle.settle(move || callback(result));
    }

    pub(super) fn open(service: DialogService, spec: DialogSpec, callback: Opened) {
        let settle = service.settle();
        let picked = move |path: PathBuf| PickedFile::at_path(path, settle.clone());
        paths(
            service,
            spec,
            Box::new(move |result| {
                callback(result.map(|paths| paths.into_iter().map(picked).collect()))
            }),
        );
    }

    pub(super) fn save(
        service: DialogService,
        spec: DialogSpec,
        name: String,
        contents: Vec<u8>,
        callback: Saved,
    ) {
        let spec = DialogSpec {
            kind: DialogKind::SaveFile {
                suggested_name: name,
            },
            ..spec
        };
        paths(
            service,
            spec,
            Box::new(move |result| {
                callback(result.and_then(|paths| {
                    match paths.into_iter().next() {
                        None => Ok(SaveOutcome::Dismissed),
                        Some(path) => std::fs::write(&path, contents)
                            .map(|()| SaveOutcome::Saved)
                            .map_err(|error| FileDialogError::Save {
                                name: path.to_string_lossy().into_owned(),
                                reason: error.to_string(),
                            }),
                    }
                }))
            }),
        );
    }

    pub(super) fn folder(service: DialogService, spec: DialogSpec, callback: Folder) {
        let spec = DialogSpec {
            kind: DialogKind::PickFolder,
            ..spec
        };
        paths(
            service,
            spec,
            Box::new(move |result| {
                callback(result.map(|paths| paths.into_iter().next().map(PickedFolder::Directory)))
            }),
        );
    }
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
mod system {
    use std::path::Path;

    use aqua_protocol::{DialogKind, DialogSpec};
    use wasm_bindgen_futures::spawn_local;

    use super::{
        Contents, DialogService, FileDialogError, Folder, Opened, PickedFile, PickedFolder, Saved,
        Selection, Settle,
    };
    use crate::web::dialogs as page;
    use crate::web::transfer::{describe, BrowserFile};

    #[derive(Clone)]
    pub(super) struct Handle(BrowserFile);

    impl Handle {
        pub(super) fn path(&self) -> Option<&Path> {
            None
        }
    }

    impl PickedFile {
        pub(in crate::services) fn in_browser(file: BrowserFile, settle: Settle) -> Self {
            Self {
                name: file.name(),
                handle: Handle(file),
                settle,
            }
        }
    }

    pub(super) fn paths(service: DialogService, _spec: DialogSpec, callback: Selection) {
        service.settle().settle(move || {
            callback(Err(FileDialogError::Unsupported(page::NO_PATHS)));
        });
    }

    pub(super) fn read(file: PickedFile, callback: Contents) {
        spawn_local(async move {
            let result = file
                .handle
                .0
                .read()
                .await
                .map_err(|error| FileDialogError::Read {
                    name: file.name,
                    reason: describe(&error),
                });
            file.settle.settle(move || callback(result));
        });
    }

    pub(super) fn open(service: DialogService, spec: DialogSpec, callback: Opened) {
        let settle = service.settle();
        let multiple = spec.kind == DialogKind::OpenFile { multiple: true };
        let choosing = page::choose(&spec.filters, page::Choice::Files { multiple });
        spawn_local(async move {
            let result = choosing.await.map(|files| {
                files
                    .into_iter()
                    .map(|file| PickedFile::in_browser(file, settle.clone()))
                    .collect()
            });
            settle.settle(move || callback(result));
        });
    }

    pub(super) fn save(
        service: DialogService,
        spec: DialogSpec,
        name: String,
        contents: Vec<u8>,
        callback: Saved,
    ) {
        let settle = service.settle();
        let saving = page::save(&spec.filters, &name, contents);
        spawn_local(async move {
            let result = saving.await.map_err(|error| FileDialogError::Save {
                name,
                reason: describe(&error),
            });
            settle.settle(move || callback(result));
        });
    }

    pub(super) fn folder(service: DialogService, spec: DialogSpec, callback: Folder) {
        let settle = service.settle();
        let choosing = page::choose(&spec.filters, page::Choice::Folder);
        spawn_local(async move {
            let result = choosing.await.and_then(|files| {
                let Some(first) = files.first() else {
                    return Ok(None);
                };
                let no_paths = FileDialogError::Unsupported(
                    "this browser cannot report relative paths inside the selected folder",
                );
                let name = page::split_root(&first.relative_path())
                    .ok_or(no_paths)?
                    .0
                    .to_owned();
                let files = files
                    .into_iter()
                    .map(|file| {
                        let relative = file.relative_path();
                        let (_, path) = page::split_root(&relative)
                            .filter(|(root, _)| *root == name)
                            .ok_or(FileDialogError::Unsupported(
                                "this browser did not return files relative to one folder",
                            ))?;
                        Ok(PickedFile {
                            name: path.to_owned(),
                            handle: Handle(file),
                            settle: settle.clone(),
                        })
                    })
                    .collect::<Result<_, FileDialogError>>()?;
                Ok(Some(PickedFolder::Listing { name, files }))
            });
            settle.settle(move || callback(result));
        });
    }
}

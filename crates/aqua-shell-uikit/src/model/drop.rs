use std::path::PathBuf;

use aqua_core::Point;
use aqua_shell::FileDrag;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Representation {
    FileUrl,
    Link,
    Media,
    Folder,
    Data,
}

#[must_use]
pub fn file_index(kinds: &[Representation], named: bool) -> Option<usize> {
    let file = kinds
        .iter()
        .position(|kind| *kind == Representation::FileUrl);
    if file.is_none() && kinds.contains(&Representation::Link) {
        return None;
    }
    kinds
        .iter()
        .position(|kind| match kind {
            Representation::Media | Representation::Folder => true,
            Representation::Data => named || file.is_some(),
            Representation::Link | Representation::FileUrl => false,
        })
        .or(file)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Slot {
    Loading,
    Kept(PathBuf),
    Lost,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Gathering {
    position: Point,
    slots: Vec<Slot>,
}

impl Gathering {
    #[must_use]
    pub fn new(position: Point, files: usize) -> Self {
        Self {
            position,
            slots: vec![Slot::Loading; files],
        }
    }

    pub fn arrived(&mut self, index: usize, file: Option<PathBuf>) -> Option<FileDrag> {
        self.slots[index] = file.map_or(Slot::Lost, Slot::Kept);
        if self.slots.contains(&Slot::Loading) {
            return None;
        }
        let paths: Vec<PathBuf> = self
            .slots
            .iter()
            .filter_map(|slot| match slot {
                Slot::Kept(path) => Some(path.clone()),
                Slot::Loading | Slot::Lost => None,
            })
            .collect();
        Some(match paths.is_empty() {
            true => FileDrag::Leave,
            false => FileDrag::Drop {
                paths,
                position: self.position,
            },
        })
    }
}

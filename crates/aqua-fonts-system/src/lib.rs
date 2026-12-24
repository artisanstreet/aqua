use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use skrifa::attribute::Style as SkrifaStyle;
use skrifa::raw::{FileRef, TableProvider};
use skrifa::string::StringId;
use skrifa::{FontRef, MetadataProvider};

#[cfg(target_vendor = "apple")]
mod coretext;
mod discovery;
#[cfg(windows)]
mod dwrite;
#[cfg(windows)]
pub use dwrite::DirectWriteError;
#[cfg(target_os = "linux")]
mod fontconfig;
#[cfg(target_os = "linux")]
pub use fontconfig::FontconfigError;
mod locale;
pub use locale::{normalize_locale, system_locale};
pub mod raster;
#[cfg(any(target_vendor = "apple", windows))]
#[path = "segment_icu.rs"]
pub mod segment;
#[cfg(feature = "testing")]
pub mod testing;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ID(FaceKey);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum FaceKey {
    Registered(u32),
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    Browser {
        family: Generic,
        page: u16,
        revision: u32,
    },
}

impl ID {
    fn registered(index: u32) -> Self {
        Self(FaceKey::Registered(index))
    }

    fn record(self) -> Option<usize> {
        match self.0 {
            FaceKey::Registered(index) => Some(index as usize),
            #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
            FaceKey::Browser { .. } => None,
        }
    }

    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    pub fn browser(family: Generic, page: u16, revision: u32) -> Self {
        Self(FaceKey::Browser {
            family,
            page,
            revision,
        })
    }

    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    pub fn browser_face(self) -> Option<(Generic, u16)> {
        match self.0 {
            FaceKey::Registered(_) => None,
            FaceKey::Browser { family, page, .. } => Some((family, page)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Style {
    Normal,
    Italic,
    Oblique,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Weight(pub u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Generic {
    SansSerif,
    Serif,
    Monospace,
    Cursive,
    Fantasy,
    Emoji,
}

#[cfg(any(target_os = "linux", target_vendor = "apple"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Everything,
    Preferred,
}

impl Generic {
    pub const ALL: [Generic; 6] = [
        Generic::SansSerif,
        Generic::Serif,
        Generic::Monospace,
        Generic::Cursive,
        Generic::Fantasy,
        Generic::Emoji,
    ];

    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    fn fallback_scope(self) -> Scope {
        match self {
            Generic::Emoji => Scope::Preferred,
            _ => Scope::Everything,
        }
    }

    #[cfg(target_os = "linux")]
    fn fontconfig_name(self) -> &'static std::ffi::CStr {
        match self {
            Generic::SansSerif => c"sans-serif",
            Generic::Serif => c"serif",
            Generic::Monospace => c"monospace",
            Generic::Cursive => c"cursive",
            Generic::Fantasy => c"fantasy",
            Generic::Emoji => c"emoji",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stretch(pub f32);

impl Stretch {
    pub const CONDENSED: Stretch = Stretch(0.75);
    pub const NORMAL: Stretch = Stretch(1.0);
    pub const EXPANDED: Stretch = Stretch(1.25);
}

#[derive(Clone, Debug)]
pub enum Source {
    File(PathBuf),
    Memory,
}

#[derive(Clone, Debug)]
pub struct FaceInfo {
    pub id: ID,
    pub source: Source,
    pub index: u32,
    pub families: Vec<String>,
    pub post_script_name: String,
    pub has_color: bool,
    pub style: Style,
    pub weight: Weight,
    pub stretch: Stretch,
}

#[derive(Clone, Copy, Debug)]
pub struct Query<'a> {
    pub family: &'a str,
    pub weight: Weight,
    pub stretch: Stretch,
    pub style: Style,
}

#[derive(Clone)]
pub struct FaceBytes {
    data: Arc<dyn AsRef<[u8]> + Send + Sync>,
    index: u32,
}

impl FaceBytes {
    pub fn bytes(&self) -> &[u8] {
        (*self.data).as_ref()
    }

    pub fn index(&self) -> u32 {
        self.index
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FaceFingerprint {
    pub path: String,
    pub index: u32,
    pub len: u64,
    pub modified: u64,
}

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
struct Mapped(memmap2::Mmap);

#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
impl AsRef<[u8]> for Mapped {
    fn as_ref(&self) -> &[u8] {
        &self.0
    }
}

enum RecordData {
    Loaded(Arc<dyn AsRef<[u8]> + Send + Sync>),
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    LazyFile(PathBuf),
}

struct Record {
    info: FaceInfo,
    data: RecordData,
}

#[derive(Debug, thiserror::Error)]
pub enum FontPreloadError {
    #[error("the system font discovery worker could not start: {0}")]
    Discovery(#[source] std::io::Error),
    #[error("the font prewarm worker could not start: {0}")]
    Prewarm(#[source] std::io::Error),
    #[cfg(target_os = "linux")]
    #[error("fontconfig could not select a fallback: {0}")]
    Lookup(#[source] FontconfigError),
    #[error("the fallback face at {path:?} could not be opened: {source}")]
    Load {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

pub struct FontDatabase {
    #[cfg(target_os = "linux")]
    fontconfig_error: Option<FontconfigError>,
    #[cfg(windows)]
    direct_write_error: Option<DirectWriteError>,
    records: Vec<Record>,
    path_records: HashMap<PathBuf, Vec<usize>>,
    fingerprints: HashMap<ID, Option<FaceFingerprint>>,
    configured: Vec<(Generic, Vec<String>)>,
    pending: Option<std::thread::JoinHandle<Self>>,
}

pub fn read_cache_file(path: impl AsRef<Path>) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

pub fn write_cache_file(path: impl AsRef<Path>, bytes: &[u8]) -> std::io::Result<()> {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let staging = path.with_extension("tmp");
    std::fs::write(&staging, bytes)?;
    std::fs::rename(&staging, path)
}

#[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
pub fn default_fallback_index_path() -> Option<PathBuf> {
    None
}

#[cfg(not(any(
    target_os = "linux",
    target_vendor = "apple",
    all(target_arch = "wasm32", target_os = "unknown")
)))]
pub fn default_fallback_index_path() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from)?;
    Some(base.join("aqua").join("font-fallback.index"))
}

#[cfg(any(target_os = "linux", target_vendor = "apple"))]
pub fn default_fallback_index_path() -> Option<PathBuf> {
    let absolute = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    let user_cache = if cfg!(target_vendor = "apple") {
        ["Library", "Caches"].iter().collect::<PathBuf>()
    } else {
        PathBuf::from(".cache")
    };
    let base = absolute("XDG_CACHE_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(user_cache)))?;
    Some(base.join("aqua").join("font-fallback.index"))
}

pub fn system_font_directories() -> Vec<PathBuf> {
    discovery::discover().directories
}

fn string_of(font: &FontRef, id: StringId) -> Option<String> {
    font.localized_strings(id)
        .english_or_first()
        .map(|string| string.chars().collect())
}

fn family_names(font: &FontRef) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for id in [StringId::TYPOGRAPHIC_FAMILY_NAME, StringId::FAMILY_NAME] {
        let mut localized: Vec<(bool, String)> = font
            .localized_strings(id)
            .map(|string| {
                let english = string
                    .language()
                    .is_none_or(|language| language.starts_with("en"));
                (!english, string.chars().collect::<String>())
            })
            .collect();
        localized.sort_by_key(|(foreign, _)| *foreign);
        for (_, name) in localized {
            if !name.is_empty() && !names.iter().any(|known| known.eq_ignore_ascii_case(&name)) {
                names.push(name);
            }
        }
    }
    names
}

pub fn has_color_tables(font: &FontRef<'_>) -> bool {
    [b"COLR", b"CBDT", b"sbix", b"SVG "]
        .iter()
        .any(|tag| font.data_for_tag(skrifa::Tag::new(tag)).is_some())
}

fn describe(font: &FontRef, index: u32, source: Source) -> Option<FaceInfo> {
    let families = family_names(font);
    if families.is_empty() {
        return None;
    }
    let attributes = font.attributes();
    let style = match attributes.style {
        SkrifaStyle::Normal => Style::Normal,
        SkrifaStyle::Italic => Style::Italic,
        SkrifaStyle::Oblique(_) => Style::Oblique,
    };
    Some(FaceInfo {
        id: ID::registered(0),
        source,
        index,
        families,
        has_color: has_color_tables(font),
        post_script_name: string_of(font, StringId::POSTSCRIPT_NAME).unwrap_or_default(),
        style,
        weight: Weight(attributes.weight.value().round().clamp(1.0, 1000.0) as u16),
        stretch: Stretch(attributes.stretch.ratio()),
    })
}

fn style_order(wanted: Style) -> [Style; 3] {
    match wanted {
        Style::Normal => [Style::Normal, Style::Oblique, Style::Italic],
        Style::Italic => [Style::Italic, Style::Oblique, Style::Normal],
        Style::Oblique => [Style::Oblique, Style::Italic, Style::Normal],
    }
}

fn weight_rank(wanted: u16, candidate: u16) -> (u8, u16) {
    match wanted {
        400..=500 => match candidate {
            c if c >= wanted && c <= 500 => (0, c - wanted),
            c if c < wanted => (1, wanted - c),
            c => (2, c - 500),
        },
        w if w < 400 => match candidate {
            c if c <= w => (0, w - c),
            c => (1, c - w),
        },
        w => match candidate {
            c if c >= w => (0, c - w),
            c => (1, w - c),
        },
    }
}

fn locate<'a>(in_file: &[&'a FaceInfo], face: &discovery::FaceRef) -> Option<&'a FaceInfo> {
    match (face, in_file) {
        (discovery::FaceRef::Indexed { index, .. }, faces) => {
            faces.iter().find(|info| info.index == *index).copied()
        }
        (discovery::FaceRef::Named { .. }, [only]) => Some(*only),
        (
            discovery::FaceRef::Named {
                post_script_name, ..
            },
            faces,
        ) => {
            let exact = faces
                .iter()
                .find(|info| info.post_script_name == *post_script_name);
            let family = |name: &str| {
                name.split_once('-')
                    .map_or(name, |(family, _)| family)
                    .to_owned()
            };
            let wanted = family(post_script_name);
            let mut same_family = faces
                .iter()
                .filter(|info| family(&info.post_script_name) == wanted);
            let only_one = match (same_family.next(), same_family.next()) {
                (Some(only), None) => Some(only),
                _ => None,
            };
            exact.or(only_one).copied()
        }
    }
}

impl FontDatabase {
    pub fn empty() -> Self {
        Self {
            #[cfg(target_os = "linux")]
            fontconfig_error: None,
            #[cfg(windows)]
            direct_write_error: None,
            records: Vec::new(),
            path_records: HashMap::new(),
            fingerprints: HashMap::new(),
            configured: Vec::new(),
            pending: None,
        }
    }

    pub fn system() -> Self {
        let mut database = Self::empty();
        database.load_system();
        database
    }

    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub fn prefetch_system(&mut self) -> Result<(), FontPreloadError> {
        if self.pending.is_none() {
            let worker = std::thread::Builder::new()
                .name("aqua-fonts".into())
                .spawn(Self::system)
                .map_err(FontPreloadError::Discovery)?;
            self.pending = Some(worker);
        }
        Ok(())
    }

    pub fn take_prefetch(&mut self) -> Option<std::thread::JoinHandle<Self>> {
        self.pending.take()
    }

    pub fn prefetch_ready(&self) -> bool {
        self.pending
            .as_ref()
            .is_some_and(std::thread::JoinHandle::is_finished)
    }

    pub fn merge_system(&mut self, discovered: Self) {
        if self.records.is_empty() {
            self.records = discovered.records;
            self.path_records = discovered.path_records;
        } else {
            let existing = self.records.len();
            for record in discovered.records {
                if let Source::File(path) = &record.info.source
                    && self
                        .path_records
                        .get(path)
                        .and_then(|faces| faces.first())
                        .is_some_and(|first| *first < existing)
                {
                    continue;
                }
                self.push_record(record);
            }
        }
        self.configured = discovered.configured;
        #[cfg(target_os = "linux")]
        if let Some(error) = discovered.fontconfig_error {
            self.fontconfig_error = Some(error);
        }
        #[cfg(windows)]
        if let Some(error) = discovered.direct_write_error {
            self.direct_write_error = Some(error);
        }
    }

    #[cfg(target_os = "linux")]
    pub fn take_fontconfig_error(&mut self) -> Option<FontconfigError> {
        self.fontconfig_error.take()
    }

    #[cfg(any(target_vendor = "apple", target_os = "linux", windows))]
    pub fn load_platform_family(&mut self, family: &str) -> bool {
        #[cfg(target_vendor = "apple")]
        let paths = coretext::family_files(family);
        #[cfg(target_os = "linux")]
        let paths = match fontconfig::family_files(family) {
            Ok(paths) => paths,
            Err(error) => {
                self.fontconfig_error = Some(error);
                return false;
            }
        };
        #[cfg(windows)]
        let paths = match dwrite::family_files(family) {
            Ok(files) => files,
            Err(error) => {
                self.direct_write_error = Some(error);
                return false;
            }
        };
        let mut loaded = false;
        for path in paths {
            if !self.path_records.contains_key(&path) && self.load_file(&path).is_ok() {
                loaded = true;
            }
        }
        loaded
    }

    #[cfg(any(target_vendor = "apple", target_os = "linux", windows))]
    pub fn load_platform_generic(&mut self, generic: Generic) -> bool {
        #[cfg(windows)]
        let faces = match dwrite::generic_lead_faces(generic, &system_locale()) {
            Ok(faces) => faces,
            Err(error) => {
                self.direct_write_error = Some(error);
                return false;
            }
        };
        #[cfg(target_vendor = "apple")]
        let faces = coretext::generic_lead_faces(generic);
        #[cfg(target_os = "linux")]
        let faces = match fontconfig::generic_lead_faces(generic) {
            Ok(faces) => faces,
            Err(error) => {
                self.fontconfig_error = Some(error);
                return false;
            }
        };
        let mut loaded = false;
        for face in &faces {
            let path = face.path();
            if !self.path_records.contains_key(path) && self.load_file(path).is_ok() {
                loaded = true;
            }
        }
        let families = self.families_of(&faces);
        #[cfg(not(windows))]
        if let Some(primary) = families.first() {
            self.load_platform_family(primary);
        }
        if !families.is_empty() {
            if let Some((_, existing)) = self
                .configured
                .iter_mut()
                .find(|(kind, _)| *kind == generic)
            {
                for name in families {
                    if !existing.iter().any(|k| k.eq_ignore_ascii_case(&name)) {
                        existing.push(name);
                    }
                }
            } else {
                self.configured.push((generic, families));
            }
            return true;
        }
        loaded
    }

    #[cfg(any(target_vendor = "apple", target_os = "linux"))]
    pub fn load_platform_character(
        &mut self,
        generic: Generic,
        character: char,
    ) -> Result<Option<ID>, FontPreloadError> {
        #[cfg(target_vendor = "apple")]
        let face = coretext::face_for(generic, character);
        #[cfg(target_os = "linux")]
        let face = fontconfig::face_for(generic, character).map_err(FontPreloadError::Lookup)?;
        let Some(face) = face else {
            return Ok(None);
        };
        self.load_reference(&face)
            .map_err(|source| FontPreloadError::Load {
                path: face.path().to_owned(),
                source,
            })
    }

    #[cfg(any(target_vendor = "apple", target_os = "linux", windows))]
    fn load_reference(&mut self, face: &discovery::FaceRef) -> std::io::Result<Option<ID>> {
        let path = face.path();
        if !self.path_records.contains_key(path) {
            self.load_file(path)?;
        }
        let faces: Vec<_> = self
            .path_records
            .get(path)
            .expect("invariant: loading a file registers its faces")
            .iter()
            .map(|&index| &self.records[index].info)
            .collect();
        Ok(locate(&faces, face).map(|info| info.id))
    }

    #[cfg(windows)]
    pub fn take_direct_write_error(&mut self) -> Option<DirectWriteError> {
        self.direct_write_error.take()
    }

    #[cfg(windows)]
    pub fn map_characters(&mut self, text: &str, locale: &str, query: Query<'_>) -> Option<ID> {
        let face = match dwrite::map_characters(text, locale, query) {
            Ok(Some(face)) => face,
            Ok(None) => return None,
            Err(error) => {
                self.direct_write_error = Some(error);
                return None;
            }
        };
        match self.load_reference(&face) {
            Ok(id) => id,
            Err(source) => {
                self.direct_write_error = Some(DirectWriteError::Load {
                    path: face.path().to_owned(),
                    source,
                });
                None
            }
        }
    }

    pub fn load_system(&mut self) {
        if let Some(worker) = self.take_prefetch() {
            let discovered = worker
                .join()
                .expect("invariant: font discovery finishes without panicking");
            self.merge_system(discovered);
            return;
        }
        let found = discovery::discover();
        #[cfg(target_os = "linux")]
        if let Some(error) = found.fontconfig_error {
            self.fontconfig_error = Some(error);
        }
        #[cfg(windows)]
        if let Some(error) = found.direct_write_error {
            self.direct_write_error = Some(error);
        }
        for path in &found.files {
            let _ = self.load_file(path);
        }
        self.configured = found
            .sorted
            .iter()
            .map(|(generic, faces)| (*generic, self.families_of(faces)))
            .collect();
        self.records.shrink_to_fit();
        self.path_records.shrink_to_fit();
    }

    fn families_of(&self, faces: &[discovery::FaceRef]) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for face in faces {
            let in_file: Vec<&FaceInfo> = self
                .path_records
                .get(face.path())
                .map(|indices| {
                    indices
                        .iter()
                        .map(|&index| &self.records[index].info)
                        .collect()
                })
                .unwrap_or_default();
            let Some(name) = locate(&in_file, face).and_then(|info| info.families.first()) else {
                continue;
            };
            if !names.iter().any(|known| known.eq_ignore_ascii_case(name)) {
                names.push(name.clone());
            }
        }
        names
    }

    pub fn configured_families(&self, generic: Generic) -> &[String] {
        self.configured
            .iter()
            .find(|(configured, _)| *configured == generic)
            .map_or(&[], |(_, names)| names.as_slice())
    }

    fn push_record(&mut self, mut record: Record) {
        let index = self.records.len();
        record.info.id = ID::registered(index as u32);
        if let Source::File(path) = &record.info.source {
            self.path_records
                .entry(path.clone())
                .or_default()
                .push(index);
        }
        self.records.push(record);
    }

    fn insert_bytes(
        &mut self,
        bytes: &[u8],
        source: Source,
        mut make_data: impl FnMut() -> RecordData,
    ) -> usize {
        let before = self.records.len();
        let faces: Vec<(u32, FaceInfo)> = match FileRef::new(bytes) {
            Ok(FileRef::Font(font)) => describe(&font, 0, source.clone())
                .map(|info| (0, info))
                .into_iter()
                .collect(),
            Ok(FileRef::Collection(collection)) => (0..collection.len())
                .filter_map(|index| {
                    let font = collection.get(index).ok()?;
                    describe(&font, index, source.clone()).map(|info| (index, info))
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        for (_, info) in faces {
            self.push_record(Record {
                info,
                data: make_data(),
            });
        }
        self.records.len() - before
    }

    fn insert(&mut self, data: Arc<dyn AsRef<[u8]> + Send + Sync>, source: Source) -> usize {
        let bytes: &[u8] = (*data).as_ref();
        let shared = Arc::clone(&data);
        self.insert_bytes(bytes, source, move || {
            RecordData::Loaded(Arc::clone(&shared))
        })
    }

    pub fn load_bytes(&mut self, data: Vec<u8>) {
        self.insert(Arc::new(data), Source::Memory);
    }

    pub fn load_static(&mut self, data: &'static [u8]) {
        self.insert(Arc::new(data), Source::Memory);
    }

    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    pub fn load_file(&mut self, _path: impl AsRef<Path>) -> Result<(), std::io::Error> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub fn load_file(&mut self, path: impl AsRef<Path>) -> Result<(), std::io::Error> {
        let path = path.as_ref();
        let file = std::fs::File::open(path)?;
        let mapped = unsafe { memmap2::Mmap::map(&file) }?;
        let owned = path.to_path_buf();
        let added = self.insert_bytes(&mapped, Source::File(owned.clone()), || {
            RecordData::LazyFile(owned.clone())
        });
        drop(mapped);
        match added {
            0 => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "no usable font face",
            )),
            _ => Ok(()),
        }
    }

    pub fn face_count(&self) -> usize {
        self.records.len()
    }

    pub fn faces(&self) -> impl Iterator<Item = &FaceInfo> + '_ {
        self.records.iter().map(|record| &record.info)
    }

    pub fn face(&self, id: ID) -> Option<&FaceInfo> {
        self.records.get(id.record()?).map(|record| &record.info)
    }

    pub fn query(&self, query: &Query) -> Option<ID> {
        let mut candidates: Vec<&FaceInfo> = self
            .faces()
            .filter(|face| {
                face.families
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(query.family))
            })
            .collect();
        if candidates.is_empty() {
            return None;
        }
        let stretch_distance = |face: &FaceInfo| (face.stretch.0 - query.stretch.0).abs();
        let best_stretch = candidates
            .iter()
            .map(|face| stretch_distance(face))
            .fold(f32::MAX, f32::min);
        candidates.retain(|face| stretch_distance(face) <= best_stretch + 1e-4);
        let style = style_order(query.style)
            .into_iter()
            .find(|style| candidates.iter().any(|face| face.style == *style))?;
        candidates.retain(|face| face.style == style);
        candidates
            .into_iter()
            .min_by_key(|face| (weight_rank(query.weight.0, face.weight.0), face.id))
            .map(|face| face.id)
    }

    pub fn fingerprint(&mut self, id: ID) -> Option<FaceFingerprint> {
        if let Some(found) = self.fingerprints.get(&id) {
            return found.clone();
        }
        let computed = self.face(id).and_then(|face| {
            let Source::File(path) = &face.source else {
                return None;
            };
            let metadata = std::fs::metadata(path).ok()?;
            let modified = metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |elapsed| elapsed.as_secs());
            Some(FaceFingerprint {
                path: path.to_string_lossy().into_owned(),
                index: face.index,
                len: metadata.len(),
                modified,
            })
        });
        self.fingerprints.insert(id, computed.clone());
        computed
    }

    pub fn face_bytes(&mut self, id: ID) -> Option<FaceBytes> {
        let record = id.record()?;
        let index = self.records.get(record)?.info.index;
        let data = match &self.records[record].data {
            RecordData::Loaded(data) => Arc::clone(data),
            #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
            RecordData::LazyFile(path) => {
                let path = path.clone();
                let file = std::fs::File::open(&path).ok()?;
                let mapped = unsafe { memmap2::Mmap::map(&file) }.ok()?;
                let shared: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(Mapped(mapped));
                if let Some(indices) = self.path_records.get(&path) {
                    for &record_index in indices {
                        if let Some(record) = self.records.get_mut(record_index) {
                            record.data = RecordData::Loaded(Arc::clone(&shared));
                        }
                    }
                } else {
                    self.records[record].data = RecordData::Loaded(Arc::clone(&shared));
                }
                shared
            }
        };
        Some(FaceBytes { data, index })
    }
}

pub fn weight_distance_order(wanted: u16, candidates: &[u16]) -> Vec<u16> {
    let mut ordered = candidates.to_vec();
    ordered.sort_by_key(|candidate| weight_rank(wanted, *candidate));
    ordered
}

#[cfg(all(test, not(all(target_arch = "wasm32", target_os = "unknown"))))]
mod tests {
    use super::*;

    fn build_two_face_ttc(ttf: &[u8]) -> Vec<u8> {
        let num_tables = u16::from_be_bytes([ttf[4], ttf[5]]) as usize;
        let dir_size = 12 + num_tables * 16;
        let ttc_header_size = 20usize;
        let data_start = ttc_header_size + dir_size * 2;
        let offset_delta = (data_start - dir_size) as u32;

        let mut shifted_dir = ttf[..dir_size].to_vec();
        for i in 0..num_tables {
            let off_pos = 12 + i * 16 + 8;
            let orig = u32::from_be_bytes([
                shifted_dir[off_pos],
                shifted_dir[off_pos + 1],
                shifted_dir[off_pos + 2],
                shifted_dir[off_pos + 3],
            ]);
            shifted_dir[off_pos..off_pos + 4].copy_from_slice(&(orig + offset_delta).to_be_bytes());
        }

        let mut out = Vec::with_capacity(data_start + ttf.len() - dir_size);
        out.extend_from_slice(b"ttcf");
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&2u32.to_be_bytes());
        out.extend_from_slice(&(ttc_header_size as u32).to_be_bytes());
        out.extend_from_slice(&((ttc_header_size + dir_size) as u32).to_be_bytes());
        out.extend_from_slice(&shifted_dir);
        out.extend_from_slice(&shifted_dir);
        out.extend_from_slice(&ttf[dir_size..]);
        out
    }

    #[test]
    fn face_bytes_shares_mapping_across_collection_via_path_index() {
        let fixture =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fonts/spline-sans-variable.ttf");
        let ttf = std::fs::read(&fixture).expect("fixture font readable");
        let ttc_bytes = build_two_face_ttc(&ttf);

        let ttc_path = std::env::temp_dir().join(format!(
            "aqua-fonts-system-ttc-test-{}.ttc",
            std::process::id()
        ));
        std::fs::write(&ttc_path, &ttc_bytes).expect("write temp ttc");

        let mut db = FontDatabase::empty();
        db.load_file(&ttc_path).expect("load 2-face ttc");
        db.load_file(&fixture).expect("load separate ttf");

        assert_eq!(db.face_count(), 3);
        assert_eq!(
            db.path_records.get(&ttc_path).map(Vec::as_slice),
            Some(&[0usize, 1usize][..])
        );
        assert_eq!(
            db.path_records.get(&fixture).map(Vec::as_slice),
            Some(&[2usize][..])
        );

        let face0 = db.face_bytes(ID::registered(0)).expect("face 0 bytes");
        assert_eq!(face0.index(), 0);

        match (&db.records[0].data, &db.records[1].data) {
            (RecordData::Loaded(a), RecordData::Loaded(b)) => assert!(Arc::ptr_eq(a, b)),
            _ => panic!("expected both collection faces to be loaded"),
        }
        assert!(matches!(db.records[2].data, RecordData::LazyFile(_)));

        let face1 = db.face_bytes(ID::registered(1)).expect("face 1 bytes");
        assert_eq!(face1.index(), 1);
        assert_eq!(face0.bytes().as_ptr(), face1.bytes().as_ptr());

        let _ = std::fs::remove_file(&ttc_path);
    }
}

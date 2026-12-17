use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use skrifa::attribute::Style as SkrifaStyle;
use skrifa::raw::FileRef;
use skrifa::string::StringId;
use skrifa::{FontRef, MetadataProvider};

#[cfg(target_vendor = "apple")]
mod coretext;
mod discovery;
#[cfg(windows)]
mod dwrite;
#[cfg(target_os = "linux")]
mod fontconfig;
pub mod raster;
#[cfg(any(target_vendor = "apple", windows))]
#[path = "segment_icu.rs"]
pub mod segment;
#[cfg(feature = "testing")]
pub mod testing;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ID(u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Style {
    Normal,
    Italic,
    Oblique,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Weight(pub u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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

pub struct FontDatabase {
    records: Vec<Record>,
    fingerprints: HashMap<ID, Option<FaceFingerprint>>,
    configured: Vec<(Generic, Vec<String>)>,
    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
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
        id: ID(0),
        source,
        index,
        families,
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
            records: Vec::new(),
            fingerprints: HashMap::new(),
            configured: Vec::new(),
            #[cfg(any(target_os = "linux", target_vendor = "apple"))]
            pending: None,
        }
    }

    pub fn system() -> Self {
        let mut database = Self::empty();
        database.load_system();
        database
    }

    #[cfg(any(target_os = "linux", target_vendor = "apple"))]
    pub fn prefetch_system(&mut self) {
        if self.pending.is_none() && self.records.is_empty() {
            self.pending = std::thread::Builder::new()
                .name("aqua-fonts".into())
                .spawn(Self::system)
                .ok();
        }
    }

    #[cfg(any(target_vendor = "apple", target_os = "linux", windows))]
    pub fn load_platform_family(&mut self, family: &str) -> bool {
        #[cfg(target_vendor = "apple")]
        let paths = coretext::family_files(family);
        #[cfg(target_os = "linux")]
        let paths = fontconfig::family_files(family);
        #[cfg(windows)]
        let paths = dwrite::family_files(family);
        let mut loaded = false;
        for path in paths {
            let already = self
                .records
                .iter()
                .any(|record| matches!(&record.info.source, Source::File(known) if *known == path));
            if !already && self.load_file(&path).is_ok() {
                loaded = true;
            }
        }
        loaded
    }

    #[cfg(any(target_vendor = "apple", target_os = "linux", windows))]
    pub fn load_platform_generic(&mut self, generic: Generic) -> bool {
        #[cfg(windows)]
        {
            let mut loaded = false;
            for name in dwrite::generic_lead_families(generic) {
                if self.load_platform_family(name) {
                    loaded = true;
                    break;
                }
            }
            return loaded;
        }
        #[cfg(any(target_vendor = "apple", target_os = "linux"))]
        {
            #[cfg(target_vendor = "apple")]
            let faces = coretext::generic_lead_faces(generic);
            #[cfg(target_os = "linux")]
            let faces = fontconfig::generic_lead_faces(generic);
            let mut loaded = false;
            for face in &faces {
                let path = face.path();
                let already = self.records.iter().any(
                    |record| matches!(&record.info.source, Source::File(known) if known == path),
                );
                if !already && self.load_file(path).is_ok() {
                    loaded = true;
                }
            }
            let families = self.families_of(&faces);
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
    }

    pub fn load_system(&mut self) {
        #[cfg(any(target_os = "linux", target_vendor = "apple"))]
        if let Some(worker) = self.pending.take()
            && self.records.is_empty()
            && let Ok(database) = worker.join()
        {
            *self = database;
            return;
        }
        let found = discovery::discover();
        for path in &found.files {
            let _ = self.load_file(path);
        }
        self.configured = found
            .sorted
            .iter()
            .map(|(generic, faces)| (*generic, self.families_of(faces)))
            .collect();
        self.records.shrink_to_fit();
    }

    fn families_of(&self, faces: &[discovery::FaceRef]) -> Vec<String> {
        let mut by_path: HashMap<&Path, Vec<&FaceInfo>> = HashMap::new();
        for face in self.faces() {
            if let Source::File(path) = &face.source {
                by_path.entry(path.as_path()).or_default().push(face);
            }
        }
        let mut names: Vec<String> = Vec::new();
        for face in faces {
            let in_file = by_path.get(face.path()).map_or(&[][..], Vec::as_slice);
            let Some(name) = locate(in_file, face).and_then(|info| info.families.first()) else {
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
        for (_, mut info) in faces {
            info.id = ID(self.records.len() as u32);
            self.records.push(Record {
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
        self.records.get(id.0 as usize).map(|record| &record.info)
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
        let index = self.records.get(id.0 as usize)?.info.index;
        let data = match &self.records[id.0 as usize].data {
            RecordData::Loaded(data) => Arc::clone(data),
            #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
            RecordData::LazyFile(path) => {
                let path = path.clone();
                let file = std::fs::File::open(&path).ok()?;
                let mapped = unsafe { memmap2::Mmap::map(&file) }.ok()?;
                let shared: Arc<dyn AsRef<[u8]> + Send + Sync> = Arc::new(Mapped(mapped));
                for record in &mut self.records {
                    if matches!(&record.data, RecordData::LazyFile(other) if *other == path) {
                        record.data = RecordData::Loaded(Arc::clone(&shared));
                    }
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

mod families;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use aqua_fonts_system::{
    FaceBytes, FontDatabase, FontPreloadError, Generic, Query, Stretch, Style, Weight, ID,
};
use aqua_media::hash::FastMap;
use icu_properties::props::{Emoji, EmojiPresentation};
use icu_properties::CodePointSetData;
use skrifa::MetadataProvider;
use unicode_script::{Script, UnicodeScript};
use unicode_segmentation::UnicodeSegmentation;

use crate::fallback::{Coverage, FallbackIndex};
use crate::optical::{self, OpticalSize};
use crate::raster::{ForegroundUse, RasterKey};
use crate::shape_cache::{ShapeCache, ShapeCacheStats};
use crate::style::{FontFamily, FontSlant, FontStretch, TextStyle};

pub type FontId = ID;

pub const SYNTHETIC_BOLD_FROM: u16 = 600;

const TEXT_PRESENTATION: char = '\u{fe0e}';
const EMOJI_PRESENTATION: char = '\u{fe0f}';

const PLATFORM_FALLBACK_FAMILIES: [&str; 19] = [
    "Segoe UI",
    "Segoe UI Symbol",
    "Segoe UI Historic",
    "Microsoft YaHei UI",
    "Microsoft JhengHei UI",
    "Yu Gothic UI",
    "Malgun Gothic",
    "Nirmala UI",
    "Ebrima",
    "Gadugi",
    "Noto Sans",
    "DejaVu Sans",
    "Helvetica Neue",
    "Hiragino Sans",
    "PingFang SC",
    "Apple SD Gothic Neo",
    "Apple Symbols",
    "Kohinoor Devanagari",
    "Arial Unicode MS",
];

const SANS_FAMILIES: [&str; 9] = [
    "Segoe UI",
    "Inter",
    "Open Sans",
    "Noto Sans",
    "DejaVu Sans",
    "Arial",
    "Liberation Sans",
    "Helvetica",
    "Ubuntu Sans",
];
const SERIF_FAMILIES: [&str; 6] = [
    "Times New Roman",
    "Georgia",
    "Noto Serif",
    "DejaVu Serif",
    "Liberation Serif",
    "Cambria",
];
const MONOSPACE_FAMILIES: [&str; 8] = [
    "Cascadia Mono",
    "Consolas",
    "Menlo",
    "Noto Sans Mono",
    "DejaVu Sans Mono",
    "Liberation Mono",
    "Courier New",
    "Ubuntu Mono",
];
const CURSIVE_FAMILIES: [&str; 3] = ["Segoe Script", "Comic Sans MS", "Z003"];
const FANTASY_FAMILIES: [&str; 2] = ["Impact", "Papyrus"];

fn default_ignorable(character: char) -> bool {
    matches!(
        character,
        '\u{00ad}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{e0100}'..='\u{e01ef}'
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EntryKey {
    id: ID,
    weight: u16,
    stretch: FontStretch,
    fake_italic: bool,
    optical: OpticalSize,
}

pub struct PrewarmJob {
    key: EntryKey,
    revision: u64,
    face_weight: u16,
    postscript_name: String,
    bytes: FaceBytes,
}

#[derive(Clone)]
pub struct PrewarmedEntry {
    key: EntryKey,
    revision: u64,
    entry: Arc<FontEntry>,
}

impl PrewarmJob {
    pub fn face(&self) -> ID {
        self.key.id
    }

    pub fn build(self) -> Option<PrewarmedEntry> {
        let entry = FontEntry::build(self.key, self.bytes, self.face_weight, self.postscript_name)?;
        (0x20u8..0x7f).for_each(|byte| {
            entry.glyph_for(char::from(byte));
        });
        crate::shape::warm_entry(&entry);
        Some(PrewarmedEntry {
            key: self.key,
            revision: self.revision,
            entry: Arc::new(entry),
        })
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct PlanKey {
    direction: harfrust::Direction,
    script: harfrust::Script,
    features: Vec<(u32, u32, u32, u32)>,
}

impl PlanKey {
    pub(crate) fn new(
        direction: harfrust::Direction,
        script: harfrust::Script,
        features: &[harfrust::Feature],
    ) -> Self {
        Self {
            direction,
            script,
            features: features
                .iter()
                .map(|feature| {
                    (
                        u32::from_be_bytes(feature.tag.to_be_bytes()),
                        feature.value,
                        feature.start,
                        feature.end,
                    )
                })
                .collect(),
        }
    }
}

pub struct FontEntry {
    id: ID,
    weight: u16,
    face_weight: u16,
    synthetic_bold: bool,
    stretch: FontStretch,
    fake_italic: bool,
    optical: OpticalSize,
    tracking_em: f32,
    bytes: FaceBytes,
    shaper_data: harfrust::ShaperData,
    shaper_instance: Option<harfrust::ShaperInstance>,
    location: skrifa::instance::Location,
    variations: Vec<aqua_fonts_system::raster::Variation>,
    units_per_em: f32,
    ascent: f32,
    descent: f32,
    cap_height: f32,
    max_width: f32,
    pub(crate) vertical_reach_em: f32,
    space: f32,
    color: bool,
    emoji: bool,
    postscript_name: String,
    ascii_glyphs: [u16; 96],
    glyphs: Mutex<HashMap<char, u16>>,
    ltr_latin_plan: std::sync::OnceLock<Arc<harfrust::ShapePlan>>,
    plans: Mutex<HashMap<PlanKey, Arc<harfrust::ShapePlan>>>,
}

impl FontEntry {
    fn build(
        key: EntryKey,
        bytes: FaceBytes,
        face_weight: u16,
        postscript_name: String,
    ) -> Option<Self> {
        let EntryKey {
            id,
            weight,
            stretch,
            fake_italic,
            optical,
        } = key;
        let font = skrifa::FontRef::from_index(bytes.bytes(), bytes.index()).ok()?;
        let axes = font.axes();
        let mut settings: Vec<(skrifa::Tag, f32)> = Vec::new();
        if axes.get_by_tag(skrifa::Tag::new(b"wght")).is_some() {
            settings.push((skrifa::Tag::new(b"wght"), f32::from(weight)));
        }
        if axes.get_by_tag(skrifa::Tag::new(b"wdth")).is_some() {
            let width = match stretch {
                FontStretch::Condensed => 75.0,
                FontStretch::Normal => 100.0,
                FontStretch::Expanded => 125.0,
            };
            settings.push((skrifa::Tag::new(b"wdth"), width));
        }
        if let Some(points) = optical.points()
            && axes.get_by_tag(optical::OPSZ).is_some()
        {
            settings.push((optical::OPSZ, points));
        }
        let variable_weight = axes.get_by_tag(skrifa::Tag::new(b"wght")).is_some();
        let synthetic_bold =
            !variable_weight && weight >= SYNTHETIC_BOLD_FROM && face_weight < SYNTHETIC_BOLD_FROM;
        let location = axes.location(settings.iter().copied());
        let metrics = font.metrics(skrifa::instance::Size::unscaled(), &location);
        let units_per_em = f32::from(metrics.units_per_em.max(1));
        let harf_font = harfrust::FontRef::from_index(bytes.bytes(), bytes.index()).ok()?;
        let shaper_data = harfrust::ShaperData::new(&harf_font);
        let shaper_instance = (!settings.is_empty()).then(|| {
            harfrust::ShaperInstance::from_variations(
                &harf_font,
                settings.iter().map(|(tag, value)| harfrust::Variation {
                    tag: harfrust::Tag::new(&tag.to_be_bytes()),
                    value: *value,
                }),
            )
        });
        let charmap = font.charmap();
        let mut ascii_glyphs = [0u16; 96];
        for (index, slot) in ascii_glyphs.iter_mut().enumerate() {
            let ch = char::from((index as u8) + 0x20);
            if let Some(glyph) = charmap.map(ch) {
                *slot = glyph.to_u32() as u16;
            }
        }
        let glyph_metrics = font.glyph_metrics(skrifa::instance::Size::unscaled(), &location);
        let cap_height = metrics
            .cap_height
            .filter(|height| *height > 0.0)
            .or_else(|| {
                ['H', 'I', 'E', 'T'].into_iter().find_map(|capital| {
                    let glyph = charmap.map(capital)?;
                    let bounds = glyph_metrics.bounds(glyph)?;
                    (bounds.y_max > 0.0).then_some(bounds.y_max)
                })
            })
            .unwrap_or(metrics.ascent);
        let space = charmap
            .map(' ')
            .and_then(|glyph| glyph_metrics.advance_width(glyph))
            .map_or(0.25, |advance| advance / units_per_em);
        let color = aqua_fonts_system::has_color_tables(&font);
        let emoji = color
            && charmap.mappings().any(|(codepoint, glyph)| {
                codepoint > 0x7f
                    && glyph.to_u32() != 0
                    && CodePointSetData::new::<Emoji>().contains32(codepoint)
            });
        let tracking_em = optical.points().map_or(0.0, |points| {
            optical::tracking_em(&font, points, units_per_em)
        });
        Some(Self {
            id,
            weight,
            face_weight,
            synthetic_bold,
            stretch,
            fake_italic,
            optical,
            tracking_em,
            shaper_data,
            shaper_instance,
            location,
            variations: settings
                .iter()
                .map(|(tag, value)| aqua_fonts_system::raster::Variation {
                    tag: tag.to_be_bytes(),
                    value: *value,
                })
                .collect(),
            units_per_em,
            ascent: metrics.ascent / units_per_em,
            descent: -metrics.descent / units_per_em,
            cap_height: cap_height / units_per_em,
            max_width: metrics.max_width.unwrap_or(0.0) / units_per_em,
            vertical_reach_em: metrics.bounds.map_or(2.0, |bounds| {
                (bounds.y_min.abs().max(bounds.y_max.abs()) / units_per_em).max(2.0)
            }),
            space,
            color,
            emoji,
            postscript_name,
            ascii_glyphs,
            glyphs: Mutex::new(HashMap::new()),
            ltr_latin_plan: std::sync::OnceLock::new(),
            plans: Mutex::new(HashMap::new()),
            bytes,
        })
    }

    pub fn id(&self) -> ID {
        self.id
    }

    pub fn weight(&self) -> u16 {
        self.weight
    }

    pub fn face_weight(&self) -> u16 {
        self.face_weight
    }

    pub fn synthetic_bold(&self) -> bool {
        self.synthetic_bold
    }

    pub fn stretch(&self) -> FontStretch {
        self.stretch
    }

    pub fn fake_italic(&self) -> bool {
        self.fake_italic
    }

    pub fn optical_size(&self) -> OpticalSize {
        self.optical
    }

    pub fn tracking_em(&self) -> f32 {
        self.tracking_em
    }

    pub fn units_per_em(&self) -> f32 {
        self.units_per_em
    }

    pub fn ascent_em(&self) -> f32 {
        self.ascent
    }

    pub fn descent_em(&self) -> f32 {
        self.descent
    }

    pub fn cap_height_em(&self) -> f32 {
        self.cap_height
    }

    pub fn max_width_em(&self) -> f32 {
        self.max_width
    }

    pub fn space_em(&self) -> f32 {
        self.space
    }

    pub fn has_color(&self) -> bool {
        self.color
    }

    pub fn postscript_name(&self) -> &str {
        &self.postscript_name
    }

    pub fn is_emoji(&self) -> bool {
        self.emoji
    }

    pub(crate) fn face_bytes(&self) -> &FaceBytes {
        &self.bytes
    }

    pub fn data(&self) -> &[u8] {
        self.bytes.bytes()
    }

    pub fn face_index(&self) -> u32 {
        self.bytes.index()
    }

    pub fn location(&self) -> &skrifa::instance::Location {
        &self.location
    }

    pub fn variations(&self) -> &[aqua_fonts_system::raster::Variation] {
        &self.variations
    }

    pub fn glyph_for(&self, character: char) -> u16 {
        let code = character as u32;
        if (0x20..0x80).contains(&code) {
            return self.ascii_glyphs[(code - 0x20) as usize];
        }
        let mut cache = self.glyphs.lock().expect("glyph cache lock poisoned");
        if let Some(found) = cache.get(&character) {
            return *found;
        }
        let glyph = skrifa::FontRef::from_index(self.bytes.bytes(), self.bytes.index())
            .ok()
            .and_then(|font| font.charmap().map(character))
            .map_or(0, |glyph| glyph.to_u32() as u16);
        if cache.len() > 8192 {
            cache.clear();
        }
        cache.insert(character, glyph);
        glyph
    }

    pub fn covers(&self, character: char) -> bool {
        default_ignorable(character) || self.glyph_for(character) != 0
    }

    pub(crate) fn with_shaper<R>(&self, run: impl FnOnce(&harfrust::Shaper<'_>) -> R) -> Option<R> {
        let font = harfrust::FontRef::from_index(self.bytes.bytes(), self.bytes.index()).ok()?;
        let shaper = self
            .shaper_data
            .shaper(&font)
            .instance(self.shaper_instance.as_ref())
            .build();
        Some(run(&shaper))
    }

    pub(crate) fn ltr_latin_plan(
        &self,
        shaper: &harfrust::Shaper<'_>,
    ) -> &Arc<harfrust::ShapePlan> {
        self.ltr_latin_plan.get_or_init(|| {
            Arc::new(harfrust::ShapePlan::new(
                shaper,
                harfrust::Direction::LeftToRight,
                Some(harfrust::script::LATIN),
                None,
                &[],
            ))
        })
    }

    pub(crate) fn shape_plan(
        &self,
        shaper: &harfrust::Shaper<'_>,
        key: PlanKey,
        features: &[harfrust::Feature],
    ) -> Arc<harfrust::ShapePlan> {
        let mut plans = self
            .plans
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(plan) = plans.get(&key) {
            return Arc::clone(plan);
        }
        let plan = Arc::new(harfrust::ShapePlan::new(
            shaper,
            key.direction,
            Some(key.script),
            None,
            features,
        ));
        if plans.len() >= PLAN_CACHE_LIMIT {
            plans.clear();
        }
        plans.insert(key, Arc::clone(&plan));
        plan
    }

    pub fn with_font<R>(&self, run: impl FnOnce(&skrifa::FontRef<'_>) -> R) -> Option<R> {
        let font = skrifa::FontRef::from_index(self.bytes.bytes(), self.bytes.index()).ok()?;
        Some(run(&font))
    }
}

const PLAN_CACHE_LIMIT: usize = 64;
const CANDIDATE_CACHE_LIMIT: usize = 512;
const COVERAGE_CACHE_LIMIT: usize = 16_384;
const SCAN_CACHE_LIMIT: usize = 8_192;

pub(crate) struct GenerationalCache<K, V> {
    current: FastMap<K, V>,
    previous: FastMap<K, V>,
    limit: usize,
}

impl<K: std::hash::Hash + Eq, V> GenerationalCache<K, V> {
    pub(crate) fn new(limit: usize) -> Self {
        Self {
            current: FastMap::default(),
            previous: FastMap::default(),
            limit,
        }
    }

    fn generation_limit(&self) -> usize {
        self.limit / 2
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<&V> {
        if self.current.contains_key(key) {
            return self.current.get(key);
        }
        let (promoted_key, promoted_value) = self.previous.remove_entry(key)?;
        let gen_limit = self.generation_limit();
        if gen_limit > 0 && self.current.len() >= gen_limit {
            self.previous = std::mem::take(&mut self.current);
        }
        Some(
            self.current
                .entry(promoted_key)
                .insert_entry(promoted_value)
                .into_mut(),
        )
    }

    pub(crate) fn insert(&mut self, key: K, value: V) {
        if self.limit == 0 {
            return;
        }
        if self.limit == 1 {
            if !self.current.contains_key(&key) {
                self.current.clear();
            }
            self.current.insert(key, value);
            return;
        }
        if let Some(existing) = self.current.get_mut(&key) {
            *existing = value;
            return;
        }
        self.previous.remove(&key);
        if self.current.len() >= self.generation_limit() {
            self.previous = std::mem::take(&mut self.current);
        }
        self.current.insert(key, value);
    }

    pub(crate) fn clear(&mut self) {
        self.current.clear();
        self.previous.clear();
    }

    pub(crate) fn retain(&mut self, mut predicate: impl FnMut(&K, &mut V) -> bool) {
        self.current.retain(|k, v| predicate(k, v));
        self.previous.retain(|k, v| predicate(k, v));
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.current.len() + self.previous.len()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum FallbackKind {
    Emoji,
    Text(Script),
}

type CandidateKey = (
    Vec<FontFamily>,
    u16,
    FontStretch,
    FontSlant,
    u32,
    FallbackKind,
);

#[cfg(windows)]
type MappedKey = (ID, u16, FontStretch, FontSlant, String);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SystemFonts {
    Disabled,
    Deferred,
    Prefetching,
    Loaded,
}

pub struct FontManager {
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    pub(crate) browser: crate::shape::browser::Fallback,
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    browser_wake: Option<Box<dyn Fn() + Send + Sync>>,
    database: FontDatabase,
    system_fonts: SystemFonts,
    preload_error: Option<FontPreloadError>,
    locale: String,
    revision: u64,
    entries: HashMap<EntryKey, Option<Arc<FontEntry>>>,
    family_cache: HashMap<(FontFamily, u16, FontStretch, FontSlant), Option<ID>>,
    formation_cache: HashMap<(ID, String), bool>,
    #[cfg(windows)]
    mapped: GenerationalCache<MappedKey, Option<ID>>,
    scan_cache: GenerationalCache<char, Option<ID>>,
    face_coverage: GenerationalCache<(ID, char), bool>,
    sized_faces: HashMap<ID, bool>,
    candidate_cache: GenerationalCache<CandidateKey, Vec<Arc<FontEntry>>>,
    ranked_faces: HashMap<u16, Arc<Vec<ID>>>,
    shape_buffer: Option<harfrust::UnicodeBuffer>,
    fallback_index: Option<FallbackIndex>,
    shapes: ShapeCache,
    bytes_shaped: usize,
    revision_mirror: Arc<AtomicU64>,
}

impl FontManager {
    pub fn new() -> Self {
        Self::with_database(FontDatabase::system(), SystemFonts::Loaded)
    }

    pub fn new_lazy() -> Self {
        Self::with_database(FontDatabase::empty(), SystemFonts::Deferred)
    }

    pub fn new_without_system_fonts() -> Self {
        Self::with_database(FontDatabase::empty(), SystemFonts::Disabled)
    }

    fn with_database(database: FontDatabase, system_fonts: SystemFonts) -> Self {
        Self {
            #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
            browser: crate::shape::browser::Fallback::new(),
            #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
            browser_wake: None,
            database,
            system_fonts,
            preload_error: None,
            locale: aqua_fonts_system::system_locale(),
            revision: 0,
            entries: HashMap::new(),
            family_cache: HashMap::new(),
            formation_cache: HashMap::new(),
            #[cfg(windows)]
            mapped: GenerationalCache::new(SCAN_CACHE_LIMIT),
            scan_cache: GenerationalCache::new(SCAN_CACHE_LIMIT),
            face_coverage: GenerationalCache::new(COVERAGE_CACHE_LIMIT),
            sized_faces: HashMap::new(),
            candidate_cache: GenerationalCache::new(CANDIDATE_CACHE_LIMIT),
            ranked_faces: HashMap::new(),
            shape_buffer: None,
            fallback_index: None,
            shapes: ShapeCache::default(),
            bytes_shaped: 0,
            revision_mirror: Arc::new(AtomicU64::new(0)),
        }
    }

    pub(crate) fn shapes_mut(&mut self) -> &mut ShapeCache {
        &mut self.shapes
    }

    pub fn shape_cache_stats(&self) -> ShapeCacheStats {
        self.shapes.stats()
    }

    pub fn revision_handle(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.revision_mirror)
    }

    fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.revision_mirror.store(self.revision, Ordering::Release);
        self.shapes.clear();
        self.entries.clear();
        self.family_cache.clear();
        self.formation_cache.clear();
        #[cfg(windows)]
        self.mapped.clear();
        self.scan_cache.clear();
        self.face_coverage.clear();
        self.sized_faces.clear();
        self.candidate_cache.clear();
        self.ranked_faces.clear();
        #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
        if let Some(wake) = &self.browser_wake {
            wake();
        }
    }

    pub fn trim_caches(&mut self) {
        self.shapes.clear();
        self.shape_buffer = None;
    }

    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    pub fn prefetch_system_fonts(&mut self) {
        if self.system_fonts == SystemFonts::Deferred {
            match self.database.prefetch_system() {
                Ok(()) => self.system_fonts = SystemFonts::Prefetching,
                Err(error) => self.preload_error = Some(error),
            }
        }
    }

    #[cfg(target_os = "linux")]
    pub fn take_fontconfig_error(&mut self) -> Option<aqua_fonts_system::FontconfigError> {
        self.database.take_fontconfig_error()
    }

    pub fn take_preload_error(&mut self) -> Option<FontPreloadError> {
        self.preload_error.take()
    }

    pub fn prewarm_failed(&mut self, error: std::io::Error) {
        self.preload_error = Some(FontPreloadError::Prewarm(error));
    }

    fn ensure_system_fonts(&mut self) {
        match self.system_fonts {
            SystemFonts::Disabled | SystemFonts::Loaded => return,
            SystemFonts::Prefetching if !self.database.prefetch_ready() => return,
            SystemFonts::Prefetching | SystemFonts::Deferred => self.database.load_system(),
        }
        self.system_loaded();
    }

    fn system_loaded(&mut self) {
        let background = self.system_fonts == SystemFonts::Prefetching;
        self.system_fonts = SystemFonts::Loaded;
        if background {
            self.invalidate();
        } else {
            self.family_cache.retain(|_, found| found.is_some());
            self.scan_cache.retain(|_, found| found.is_some());
            self.candidate_cache.clear();
            self.ranked_faces.clear();
        }
    }

    pub fn set_locale(&mut self, locale: &str) {
        let locale = aqua_fonts_system::normalize_locale(locale);
        if locale != self.locale {
            self.locale = locale;
            self.invalidate();
        }
    }

    pub fn font_revision(&self) -> u64 {
        self.revision
    }

    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    pub fn on_browser_font_change(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.browser_wake = Some(Box::new(wake));
    }

    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    pub fn set_browser_families(
        &mut self,
        families: aqua_fonts_system::raster::canvas::BrowserFamilies,
    ) {
        if self.browser.set_families(families) {
            self.invalidate();
        }
    }

    pub fn load_font_bytes(&mut self, data: Vec<u8>) {
        self.database.load_bytes(data);
        self.invalidate();
    }

    pub fn load_font_static(&mut self, data: &'static [u8]) {
        self.database.load_static(data);
        self.invalidate();
    }

    pub fn load_font_file(
        &mut self,
        path: impl AsRef<std::path::Path>,
    ) -> Result<(), std::io::Error> {
        let loaded = self.database.load_file(path);
        if loaded.is_ok() {
            self.invalidate();
        }
        loaded
    }

    pub fn face_count(&self) -> usize {
        self.database.face_count()
    }

    pub fn has_family(&self, family: &str) -> bool {
        self.database.faces().any(|face| {
            face.families
                .iter()
                .any(|name| name.eq_ignore_ascii_case(family))
        })
    }

    pub fn family_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .database
            .faces()
            .flat_map(|face| face.families.iter().cloned())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    pub fn export_face_data(&mut self, face: ID) -> Option<Vec<u8>> {
        self.database
            .face_bytes(face)
            .map(|bytes| bytes.bytes().to_vec())
    }

    pub fn face_for_family(&self, family: &str) -> Option<ID> {
        self.query_name(family, 400, FontStretch::Normal, FontSlant::Normal)
    }

    pub fn first_face(&self) -> Option<ID> {
        self.database.faces().next().map(|face| face.id)
    }

    pub fn postscript_name(&self, id: ID) -> Option<&str> {
        self.database
            .face(id)
            .map(|face| face.post_script_name.as_str())
    }

    #[must_use]
    pub fn bytes_shaped(&self) -> usize {
        self.bytes_shaped
    }

    pub(crate) fn count_shaped(&mut self, bytes: usize) {
        self.bytes_shaped += bytes;
    }

    pub(crate) fn take_buffer(&mut self) -> harfrust::UnicodeBuffer {
        self.shape_buffer.take().unwrap_or_default()
    }

    pub(crate) fn return_buffer(&mut self, buffer: harfrust::UnicodeBuffer) {
        self.shape_buffer = Some(buffer);
    }

    fn query_name(
        &self,
        name: &str,
        weight: u16,
        stretch: FontStretch,
        slant: FontSlant,
    ) -> Option<ID> {
        let query = Query {
            family: name,
            weight: Weight(weight),
            stretch: query_stretch(stretch),
            style: query_style(slant),
        };
        let found = self.database.query(&query)?;
        let matches = self.database.face(found).is_some_and(|face| {
            face.families
                .iter()
                .any(|family| family.eq_ignore_ascii_case(name))
        });
        matches.then_some(found)
    }

    fn resolve_family(
        &mut self,
        family: &FontFamily,
        weight: u16,
        stretch: FontStretch,
        slant: FontSlant,
    ) -> Option<ID> {
        let key = (family.clone(), weight, stretch, slant);
        if let Some(found) = self.family_cache.get(&key) {
            return *found;
        }
        let built_in: &[&str] = match family {
            FontFamily::Named(_) => &[],
            FontFamily::SansSerif => &SANS_FAMILIES,
            FontFamily::Serif => &SERIF_FAMILIES,
            FontFamily::Monospace => &MONOSPACE_FAMILIES,
            FontFamily::Cursive => &CURSIVE_FAMILIES,
            FontFamily::Fantasy => &FANTASY_FAMILIES,
        };
        let names: Vec<&str> = match family {
            FontFamily::Named(name) => vec![name.as_str()],
            generic => self
                .database
                .configured_families(generic_of(generic))
                .iter()
                .map(String::as_str)
                .chain(built_in.iter().copied())
                .collect(),
        };
        let found = names
            .into_iter()
            .find_map(|name| self.query_name(name, weight, stretch, slant));
        let found = match found {
            Some(id) => Some(id),
            None if matches!(
                self.system_fonts,
                SystemFonts::Deferred | SystemFonts::Prefetching
            ) =>
            {
                #[cfg(any(target_vendor = "apple", target_os = "linux", windows))]
                {
                    let on_demand = match family {
                        FontFamily::Named(name) => {
                            if self.database.load_platform_family(name) {
                                self.ranked_faces.clear();
                            }
                            self.query_name(name, weight, stretch, slant)
                        }
                        generic => {
                            if self.database.load_platform_generic(generic_of(generic)) {
                                self.ranked_faces.clear();
                            }
                            self.database
                                .configured_families(generic_of(generic))
                                .iter()
                                .map(String::as_str)
                                .chain(built_in.iter().copied())
                                .find_map(|name| self.query_name(name, weight, stretch, slant))
                        }
                    };
                    if let Some(id) = on_demand {
                        self.family_cache.insert(key, Some(id));
                        return Some(id);
                    }
                }
                self.ensure_system_fonts();
                let retry: Vec<&str> = match family {
                    FontFamily::Named(name) => vec![name.as_str()],
                    generic => self
                        .database
                        .configured_families(generic_of(generic))
                        .iter()
                        .map(String::as_str)
                        .chain(built_in.iter().copied())
                        .collect(),
                };
                retry
                    .into_iter()
                    .find_map(|name| self.query_name(name, weight, stretch, slant))
            }
            None => None,
        };
        self.family_cache.insert(key, found);
        found
    }

    fn entry_job(&mut self, id: ID, style: &TextStyle) -> Option<PrewarmJob> {
        let optical = self.optical_size(id, style.size_px);
        let face = self.database.face(id)?;
        let fake_italic = style.slant != FontSlant::Normal && face.style == Style::Normal;
        let key = EntryKey {
            id,
            weight: style.weight.0,
            stretch: style.stretch,
            fake_italic,
            optical,
        };
        if self.entries.contains_key(&key) {
            return None;
        }
        let (face_weight, postscript_name) = (face.weight.0, face.post_script_name.clone());
        let bytes = self.database.face_bytes(id)?;
        Some(PrewarmJob {
            key,
            revision: self.revision,
            face_weight,
            postscript_name,
            bytes,
        })
    }

    pub fn prewarm_jobs(&mut self, styles: &[TextStyle]) -> Vec<PrewarmJob> {
        if matches!(
            self.system_fonts,
            SystemFonts::Deferred | SystemFonts::Prefetching
        ) {
            return Vec::new();
        }
        let mut jobs: Vec<PrewarmJob> = Vec::new();
        for style in styles {
            let mut ids: Vec<ID> = self.primary_id(style).into_iter().collect();
            for family in style.families.iter().skip(1) {
                ids.extend(self.resolve_family(family, style.weight.0, style.stretch, style.slant));
            }
            ids.extend(
                self.database
                    .configured_families(Generic::Emoji)
                    .first()
                    .and_then(|name| {
                        self.query_name(name, style.weight.0, style.stretch, style.slant)
                    }),
            );
            for id in ids {
                let job = self.entry_job(id, style);
                let fresh = job.filter(|job| jobs.iter().all(|queued| queued.key != job.key));
                jobs.extend(fresh);
            }
        }
        jobs
    }

    pub fn install_prewarmed(&mut self, prewarmed: PrewarmedEntry) -> bool {
        let current =
            prewarmed.revision == self.revision && !self.entries.contains_key(&prewarmed.key);
        if current {
            self.entries.insert(prewarmed.key, Some(prewarmed.entry));
        }
        current
    }

    fn optical_size(&mut self, id: ID, size_px: f32) -> OpticalSize {
        let sized = match self.sized_faces.get(&id) {
            Some(sized) => *sized,
            None => {
                let sized = self.database.face_bytes(id).is_some_and(|bytes| {
                    skrifa::FontRef::from_index(bytes.bytes(), bytes.index())
                        .is_ok_and(|font| optical::varies_with_size(&font))
                });
                self.sized_faces.insert(id, sized);
                sized
            }
        };
        match sized {
            true => OpticalSize::at(size_px),
            false => OpticalSize::Independent,
        }
    }

    fn entry_for(
        &mut self,
        id: ID,
        weight: u16,
        stretch: FontStretch,
        slant: FontSlant,
        optical: OpticalSize,
    ) -> Option<Arc<FontEntry>> {
        let face_style = self.database.face(id)?.style;
        let fake_italic = slant != FontSlant::Normal && face_style == Style::Normal;
        let key = EntryKey {
            id,
            weight,
            stretch,
            fake_italic,
            optical,
        };
        if let Some(found) = self.entries.get(&key) {
            return found.clone();
        }
        let postscript_name = self.database.face(id)?.post_script_name.clone();
        let face_weight = self.database.face(id)?.weight.0;
        let built = self
            .database
            .face_bytes(id)
            .and_then(|bytes| FontEntry::build(key, bytes, face_weight, postscript_name));
        let built = built.map(Arc::new);
        self.entries.insert(key, built.clone());
        built
    }

    pub fn entry_with(
        &mut self,
        id: ID,
        weight: u16,
        stretch: FontStretch,
        synthetic_italic: bool,
        optical: OpticalSize,
    ) -> Option<Arc<FontEntry>> {
        let slant = if synthetic_italic {
            FontSlant::Italic
        } else {
            FontSlant::Normal
        };
        self.entry_for(id, weight, stretch, slant, optical)
    }

    pub fn entry(&mut self, id: ID, style: &TextStyle) -> Option<Arc<FontEntry>> {
        let optical = self.optical_size(id, style.size_px);
        self.entry_for(id, style.weight.0, style.stretch, style.slant, optical)
    }

    pub(crate) fn foreground_use(&mut self, key: &RasterKey) -> ForegroundUse {
        self.entry_with(
            key.font_id,
            key.weight,
            key.stretch,
            key.synthetic_italic,
            key.optical,
        )
        .filter(|entry| entry.has_color())
        .and_then(|entry| entry.with_font(|font| ForegroundUse::of(font, &entry, key.glyph_id)))
        .unwrap_or(ForegroundUse::Ignored)
    }

    pub fn primary(&mut self, style: &TextStyle) -> Option<Arc<FontEntry>> {
        let id = self.primary_id(style)?;
        self.entry(id, style)
    }

    fn primary_id(&mut self, style: &TextStyle) -> Option<ID> {
        let default = [FontFamily::SansSerif];
        let families = if style.families.is_empty() {
            &default[..]
        } else {
            &style.families[..]
        };
        families
            .iter()
            .find_map(|family| {
                self.resolve_family(family, style.weight.0, style.stretch, style.slant)
            })
            .or_else(|| {
                self.resolve_family(
                    &FontFamily::SansSerif,
                    style.weight.0,
                    style.stretch,
                    style.slant,
                )
            })
            .or_else(|| self.first_face())
    }

    fn fallback_candidates(
        &mut self,
        style: &TextStyle,
        kind: FallbackKind,
    ) -> Vec<Arc<FontEntry>> {
        let key = (
            style.families.clone(),
            style.weight.0,
            style.stretch,
            style.slant,
            style.size_px.to_bits(),
            kind,
        );
        if let Some(found) = self.candidate_cache.get(&key) {
            return found.clone();
        }
        let candidates = self.build_fallback_candidates(style, kind);
        self.candidate_cache.insert(key, candidates.clone());
        candidates
    }

    fn fallback_names(&self, style: &TextStyle, kind: FallbackKind) -> Vec<String> {
        let mut names = Vec::new();
        for family in style.families.iter().skip(1) {
            match family {
                FontFamily::Named(name) => names.push(name.clone()),
                generic => names.extend(
                    self.database
                        .configured_families(generic_of(generic))
                        .first()
                        .cloned(),
                ),
            }
        }
        if kind == FallbackKind::Text(Script::Han) {
            names.extend(
                families::han(&self.locale)
                    .iter()
                    .copied()
                    .map(str::to_owned),
            );
        }
        if kind == FallbackKind::Emoji {
            names.extend(
                self.database
                    .configured_families(Generic::Emoji)
                    .iter()
                    .cloned(),
            );
            names.extend(
                self.database
                    .faces()
                    .filter(|face| face.has_color)
                    .filter_map(|face| face.families.first().cloned()),
            );
        }
        let generic = style
            .families
            .first()
            .map_or(Generic::SansSerif, generic_of);
        names.extend(self.database.configured_families(generic).iter().cloned());
        if let FallbackKind::Text(script) = kind {
            names.extend(
                families::for_script(script)
                    .iter()
                    .copied()
                    .map(str::to_owned),
            );
        }
        names.extend(
            PLATFORM_FALLBACK_FAMILIES
                .iter()
                .copied()
                .map(str::to_owned),
        );
        names
    }

    fn build_fallback_candidates(
        &mut self,
        style: &TextStyle,
        kind: FallbackKind,
    ) -> Vec<Arc<FontEntry>> {
        self.ensure_system_fonts();
        #[cfg(any(target_vendor = "apple", target_os = "linux", windows))]
        if self.system_fonts == SystemFonts::Prefetching {
            for family in style.families.iter().skip(1) {
                self.resolve_family(family, style.weight.0, style.stretch, style.slant);
            }
            if kind == FallbackKind::Emoji {
                self.database.load_platform_generic(Generic::Emoji);
            }
        }
        let names = self.fallback_names(style, kind);
        let mut candidates: Vec<Arc<FontEntry>> = Vec::new();
        for name in names {
            let Some(id) = self.query_name(&name, style.weight.0, style.stretch, style.slant)
            else {
                continue;
            };
            if candidates.iter().any(|entry| entry.id == id) {
                continue;
            }
            if let Some(entry) = self.entry(id, style) {
                candidates.push(entry);
            }
        }
        candidates
    }

    pub fn use_fallback_index(&mut self, persisted: Option<&[u8]>) {
        self.fallback_index = Some(
            persisted
                .and_then(FallbackIndex::decode)
                .unwrap_or_default(),
        );
        self.face_coverage.clear();
        self.scan_cache.clear();
    }

    pub fn fallback_index_snapshot(&mut self) -> Option<Vec<u8>> {
        self.fallback_index
            .as_mut()
            .and_then(FallbackIndex::take_snapshot)
    }

    pub fn fallback_index_len(&self) -> usize {
        self.fallback_index.as_ref().map_or(0, FallbackIndex::len)
    }

    fn indexed_cover(&mut self, id: ID, character: char) -> Option<bool> {
        self.fallback_index.as_ref()?;
        let fingerprint = self.database.fingerprint(id)?;
        if let Some(coverage) = self
            .fallback_index
            .as_ref()
            .and_then(|index| index.lookup(&fingerprint))
        {
            return Some(coverage.contains(character as u32));
        }
        let bytes = self.database.face_bytes(id)?;
        let font = skrifa::FontRef::from_index(bytes.bytes(), bytes.index()).ok()?;
        let coverage =
            Coverage::from_codepoints(font.charmap().mappings().map(|(codepoint, _)| codepoint));
        let covered = coverage.contains(character as u32);
        self.fallback_index.as_mut()?.insert(&fingerprint, coverage);
        Some(covered)
    }

    fn face_covers(&mut self, id: ID, character: char) -> bool {
        if let Some(found) = self.face_coverage.get(&(id, character)) {
            return *found;
        }
        let indexed = self.indexed_cover(id, character);
        let covered = indexed.unwrap_or_else(|| {
            self.database.face_bytes(id).is_some_and(|bytes| {
                skrifa::FontRef::from_index(bytes.bytes(), bytes.index())
                    .ok()
                    .and_then(|font| font.charmap().map(character))
                    .is_some()
            })
        });
        self.face_coverage.insert((id, character), covered);
        covered
    }

    fn ranked_faces_for(&mut self, weight: u16) -> Arc<Vec<ID>> {
        if let Some(ranked) = self.ranked_faces.get(&weight) {
            return Arc::clone(ranked);
        }
        let mut ranked: Vec<ID> = Vec::with_capacity(self.database.face_count());
        ranked.extend(self.database.faces().map(|face| face.id));
        let database = &self.database;
        ranked.sort_by(|&a, &b| {
            let fa = database.face(a).expect("face id came from database");
            let fb = database.face(b).expect("face id came from database");
            (
                fa.style != Style::Normal,
                fa.weight.0.abs_diff(weight),
                fa.post_script_name.as_str(),
            )
                .cmp(&(
                    fb.style != Style::Normal,
                    fb.weight.0.abs_diff(weight),
                    fb.post_script_name.as_str(),
                ))
        });
        let ranked = Arc::new(ranked);
        self.ranked_faces.insert(weight, Arc::clone(&ranked));
        ranked
    }

    fn scan_for(&mut self, character: char, style: &TextStyle) -> Option<Arc<FontEntry>> {
        if let Some(found) = self.scan_cache.get(&character).copied() {
            return found.and_then(|id| self.entry(id, style));
        }
        self.ensure_system_fonts();
        #[cfg(any(target_vendor = "apple", target_os = "linux"))]
        if self.system_fonts == SystemFonts::Prefetching {
            let generic = style
                .families
                .first()
                .map_or(Generic::SansSerif, generic_of);
            match self.database.load_platform_character(generic, character) {
                Ok(Some(id)) => {
                    self.ranked_faces.clear();
                    self.scan_cache.insert(character, Some(id));
                    return self.entry(id, style);
                }
                Ok(None) => {}
                Err(error) => self.preload_error = Some(error),
            }
        }
        let ranked = self.ranked_faces_for(style.weight.0);
        let found = ranked
            .iter()
            .copied()
            .find(|&id| self.face_covers(id, character));
        self.scan_cache.insert(character, found);
        found.and_then(|id| self.entry(id, style))
    }

    #[cfg(windows)]
    pub fn take_direct_write_error(&mut self) -> Option<aqua_fonts_system::DirectWriteError> {
        self.database.take_direct_write_error()
    }

    #[cfg(windows)]
    fn mapped_fallback(
        &mut self,
        primary: &FontEntry,
        style: &TextStyle,
        grapheme: &str,
        selected: Option<Arc<FontEntry>>,
    ) -> Option<Arc<FontEntry>> {
        if self.system_fonts == SystemFonts::Disabled
            || selected.as_ref().is_some_and(|entry| {
                entry.is_emoji() && presents_as_emoji(grapheme)
                    || style.families.iter().skip(1).any(|family| {
                        self.resolve_family(family, style.weight.0, style.stretch, style.slant)
                            == Some(entry.id)
                    })
            })
        {
            return selected;
        }
        let key = (
            primary.id,
            style.weight.0,
            style.stretch,
            style.slant,
            grapheme.to_owned(),
        );
        let mapped = match self.mapped.get(&key).copied() {
            Some(mapped) => mapped,
            None => {
                let family = self
                    .database
                    .face(primary.id)
                    .and_then(|face| face.families.first())
                    .cloned()
                    .expect("invariant: a primary face has a family");
                let mapped = self.database.map_characters(
                    grapheme,
                    &self.locale,
                    Query {
                        family: &family,
                        weight: Weight(style.weight.0),
                        stretch: query_stretch(style.stretch),
                        style: query_style(style.slant),
                    },
                );
                self.mapped.insert(key, mapped);
                mapped
            }
        };
        mapped
            .filter(|id| *id != primary.id)
            .and_then(|id| self.entry(id, style))
            .filter(|entry| grapheme.chars().all(|ch| entry.covers(ch)))
            .or(selected)
    }

    pub(crate) fn font_runs(
        &mut self,
        text: &str,
        style: &TextStyle,
    ) -> Vec<(std::ops::Range<usize>, Option<Arc<FontEntry>>, bool)> {
        let Some(primary) = self.primary(style) else {
            return vec![(0..text.len(), None, false)];
        };
        if text.is_ascii()
            && (!cfg!(all(target_arch = "wasm32", target_os = "unknown"))
                || text.chars().all(|ch| ch == '\t' || primary.covers(ch)))
        {
            return vec![(0..text.len(), Some(primary), false)];
        }
        let mut active = None;
        let mut runs: Vec<(std::ops::Range<usize>, Option<Arc<FontEntry>>, bool)> = Vec::new();
        for (index, grapheme) in text.grapheme_indices(true) {
            let emoji = !primary.is_emoji() && presents_as_emoji(grapheme);
            let fallback = if grapheme.is_ascii()
                || (!emoji && grapheme.chars().all(|ch| primary.covers(ch)))
            {
                None
            } else {
                let first = grapheme.chars().find(|ch| !default_ignorable(*ch));
                let kind = if emoji {
                    FallbackKind::Emoji
                } else {
                    FallbackKind::Text(first.map_or(Script::Common, |ch| ch.script()))
                };
                if !matches!(active, Some((current, _)) if current == kind) {
                    active = Some((kind, self.fallback_candidates(style, kind)));
                }
                let (_, candidates) = active
                    .as_ref()
                    .expect("invariant: a candidate list exists for the active script");
                let slot = emoji
                    .then(|| emoji_slot(candidates, grapheme))
                    .flatten()
                    .or_else(|| {
                        select_cluster(
                            grapheme,
                            candidates.len(),
                            |ch| primary.covers(ch),
                            |slot, ch| candidates[slot].covers(ch),
                            |slot| self.forms_single(&candidates[slot], grapheme, style),
                        )
                    });
                let selected = slot.map(|slot| Arc::clone(&candidates[slot]));
                #[cfg(windows)]
                let selected = self.mapped_fallback(&primary, style, grapheme, selected);
                selected.or_else(|| {
                    first
                        .filter(|ch| !primary.covers(*ch))
                        .and_then(|ch| self.scan_for(ch, style))
                        .filter(|entry| grapheme.chars().all(|ch| entry.covers(ch)))
                })
            };
            let (entry, fallback) = match fallback {
                Some(entry) => (entry, true),
                None => (primary.clone(), false),
            };
            let end = index + grapheme.len();
            #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
            if grapheme != "\t"
                && (!grapheme.chars().all(|ch| entry.covers(ch))
                    || (!entry.has_color()
                        && aqua_fonts_system::raster::canvas::presents_as_emoji(grapheme)))
            {
                match runs.last_mut() {
                    Some((range, None, _)) => range.end = end,
                    _ => runs.push((index..end, None, true)),
                }
                continue;
            }
            match runs.last_mut() {
                Some((range, existing, flag))
                    if existing.as_ref().is_some_and(|e| Arc::ptr_eq(e, &entry))
                        && *flag == fallback =>
                {
                    range.end = end;
                }
                _ => runs.push((index..end, Some(entry), fallback)),
            }
        }
        runs
    }

    fn forms_single(&mut self, entry: &Arc<FontEntry>, grapheme: &str, style: &TextStyle) -> bool {
        let key = (entry.id, grapheme.to_owned());
        if let Some(value) = self.formation_cache.get(&key) {
            return *value;
        }
        let glyphs = crate::shape::shape_run(
            self,
            entry,
            grapheme,
            &crate::shape::ShapeParams {
                size_px: style.size_px.max(1.0),
                rtl: false,
                features: &[],
                letter_spacing_px: 0.0,
            },
        );
        let emoji = entry.is_emoji();
        let mut count = 0usize;
        let mut valid = true;
        for glyph in &glyphs {
            if glyph.glyph_id == 0 {
                valid = false;
                break;
            }
            if emoji && glyph.glyph_id == 3 {
                continue;
            }
            count += 1;
        }
        let result = valid && count == 1;
        if self.formation_cache.len() < 512 {
            self.formation_cache.insert(key, result);
        }
        result
    }
}

fn presents_as_emoji(grapheme: &str) -> bool {
    let emoji_presentation = CodePointSetData::new::<EmojiPresentation>();
    !grapheme.is_ascii()
        && !grapheme.contains(TEXT_PRESENTATION)
        && (grapheme.contains(EMOJI_PRESENTATION)
            || grapheme
                .chars()
                .find(|ch| !default_ignorable(*ch))
                .is_some_and(|ch| emoji_presentation.contains(ch)))
}

fn emoji_slot(candidates: &[Arc<FontEntry>], grapheme: &str) -> Option<usize> {
    candidates.iter().position(|candidate| {
        candidate.is_emoji() && grapheme.chars().all(|ch| candidate.covers(ch))
    })
}

pub(crate) fn generic_of(family: &FontFamily) -> Generic {
    match family {
        FontFamily::Named(_) | FontFamily::SansSerif => Generic::SansSerif,
        FontFamily::Serif => Generic::Serif,
        FontFamily::Monospace => Generic::Monospace,
        FontFamily::Cursive => Generic::Cursive,
        FontFamily::Fantasy => Generic::Fantasy,
    }
}

pub(crate) fn query_stretch(stretch: FontStretch) -> Stretch {
    match stretch {
        FontStretch::Condensed => Stretch::CONDENSED,
        FontStretch::Normal => Stretch::NORMAL,
        FontStretch::Expanded => Stretch::EXPANDED,
    }
}

fn query_style(slant: FontSlant) -> Style {
    match slant {
        FontSlant::Normal => Style::Normal,
        FontSlant::Italic => Style::Italic,
        FontSlant::Oblique => Style::Oblique,
    }
}

impl Default for FontManager {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone)]
pub struct SharedFonts {
    inner: Arc<Mutex<FontManager>>,
    revision: Arc<AtomicU64>,
}

impl Default for SharedFonts {
    fn default() -> Self {
        Self::new()
    }
}

impl SharedFonts {
    pub fn new() -> Self {
        Self::wrap(FontManager::new())
    }

    pub fn new_lazy() -> Self {
        Self::wrap(FontManager::new_lazy())
    }

    pub fn without_system_fonts() -> Self {
        Self::wrap(FontManager::new_without_system_fonts())
    }

    pub fn wrap(manager: FontManager) -> Self {
        Self {
            revision: manager.revision_handle(),
            inner: Arc::new(Mutex::new(manager)),
        }
    }

    pub fn finish_system_preload(&self) {
        let pending = self.lock().database.take_prefetch();
        if let Some(worker) = pending {
            let discovered = worker
                .join()
                .expect("invariant: font discovery finishes without panicking");
            let mut fonts = self.lock();
            fonts.database.merge_system(discovered);
            fonts.system_loaded();
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::Acquire)
    }

    pub fn lock(&self) -> std::sync::MutexGuard<'_, FontManager> {
        self.inner.lock().expect("font manager lock poisoned")
    }
}

pub fn select_cluster(
    grapheme: &str,
    candidate_count: usize,
    primary_covers: impl Fn(char) -> bool,
    candidate_covers: impl Fn(usize, char) -> bool,
    mut forms_single: impl FnMut(usize) -> bool,
) -> Option<usize> {
    if grapheme.is_ascii() || grapheme.chars().all(&primary_covers) {
        return None;
    }
    let full: Vec<_> = (0..candidate_count)
        .filter(|index| grapheme.chars().all(|ch| candidate_covers(*index, ch)))
        .collect();
    if let Some(&first) = full.first() {
        if grapheme.chars().count() == 1 {
            return Some(first);
        }
        return full
            .into_iter()
            .find(|index| forms_single(*index))
            .or(Some(first));
    }
    let first = grapheme.chars().next()?;
    if primary_covers(first) {
        None
    } else {
        (0..candidate_count).find(|index| candidate_covers(*index, first))
    }
}

#[cfg(all(test, windows))]
pub(crate) const TEST_FONT_FILE: &str = r"C:\Windows\Fonts\arial.ttf";

#[cfg(all(test, target_vendor = "apple"))]
pub(crate) const TEST_FONT_FILE: &str = "/System/Library/Fonts/Supplemental/Arial.ttf";

#[cfg(all(test, not(any(windows, target_vendor = "apple"))))]
pub(crate) const TEST_FONT_FILE: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generational_cache_never_exceeds_limit_and_retains_hot_keys() {
        let mut cache = GenerationalCache::new(8);
        for n in 0..100u32 {
            cache.insert(n, n);
            assert!(cache.len() <= 8);
        }
        assert_eq!(cache.get(&99), Some(&99));
        cache.insert(99, 7);
        assert_eq!(cache.get(&99), Some(&7));
        assert!(cache.len() <= 8);

        let mut hot_cache = GenerationalCache::new(8);
        for n in 0..4u32 {
            hot_cache.insert(n, n * 10);
        }
        hot_cache.insert(4, 40);
        assert_eq!(hot_cache.get(&0), Some(&0));
        for n in 5..9u32 {
            hot_cache.insert(n, n * 10);
            assert!(hot_cache.len() <= 8);
        }
        assert_eq!(hot_cache.get(&0), Some(&0));
        assert_eq!(hot_cache.get(&1), None);
        assert_eq!(hot_cache.get(&2), None);
        assert_eq!(hot_cache.get(&3), None);

        let mut zero = GenerationalCache::new(0);
        zero.insert(1u32, 2u32);
        assert_eq!(zero.len(), 0);
        assert_eq!(zero.get(&1), None);

        let mut single = GenerationalCache::new(1);
        single.insert(1u32, 10u32);
        single.insert(2u32, 20u32);
        assert_eq!(single.len(), 1);
        assert_eq!(single.get(&1), None);
        assert_eq!(single.get(&2), Some(&20));

        let mut odd = GenerationalCache::new(7);
        for n in 0..30u32 {
            odd.insert(n, n);
            assert!(odd.len() <= 7);
        }
    }

    #[test]
    fn ranked_faces_clears_on_font_loads_and_deferred_system_load() {
        let mut mgr = FontManager::new_without_system_fonts();
        mgr.load_font_file(TEST_FONT_FILE)
            .expect("test host needs its platform test font");
        let _ = mgr.ranked_faces_for(400);
        assert!(mgr.ranked_faces.contains_key(&400));

        let data = std::fs::read(TEST_FONT_FILE).expect("test host needs its platform test font");
        mgr.load_font_bytes(data.clone());
        assert!(mgr.ranked_faces.is_empty());

        let _ = mgr.ranked_faces_for(400);
        assert!(mgr.ranked_faces.contains_key(&400));
        let leaked: &'static [u8] = Box::leak(data.into_boxed_slice());
        mgr.load_font_static(leaked);
        assert!(mgr.ranked_faces.is_empty());

        let _ = mgr.ranked_faces_for(400);
        assert!(mgr.ranked_faces.contains_key(&400));
        mgr.load_font_file(TEST_FONT_FILE)
            .expect("test host needs its platform test font");
        assert!(mgr.ranked_faces.is_empty());

        let mut lazy = FontManager::new_lazy();
        let _ = lazy.ranked_faces_for(400);
        assert!(lazy.ranked_faces.contains_key(&400));
        lazy.ensure_system_fonts();
        assert!(lazy.ranked_faces.is_empty());
    }

    #[test]
    fn ranked_faces_matches_baseline_tie_break_order() {
        let mut mgr = FontManager::new();
        for weight in [300u16, 400, 700] {
            let cached = mgr.ranked_faces_for(weight);
            let mut expected: Vec<(ID, u16, bool, String)> = mgr
                .database
                .faces()
                .map(|face| {
                    (
                        face.id,
                        face.weight.0.abs_diff(weight),
                        face.style == Style::Normal,
                        face.post_script_name.clone(),
                    )
                })
                .collect();
            expected.sort_by(|a, b| (!a.2, a.1, &a.3).cmp(&(!b.2, b.1, &b.3)));
            let expected_ids: Vec<ID> = expected.into_iter().map(|(id, ..)| id).collect();
            assert_eq!(cached.as_slice(), expected_ids.as_slice());
        }
    }

    #[test]
    fn empty_manager_has_no_faces() {
        let mgr = FontManager::new_without_system_fonts();
        assert_eq!(mgr.face_count(), 0);
    }

    #[test]
    fn shared_fonts_are_send_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<SharedFonts>();
        assert_send_sync::<FontManager>();
        assert_send_sync::<FontEntry>();
    }

    #[test]
    fn font_loads_bump_revision() {
        let mut mgr = FontManager::new_without_system_fonts();
        assert_eq!(mgr.font_revision(), 0);
        let r0 = mgr.font_revision();
        mgr.load_font_file(TEST_FONT_FILE)
            .expect("test host needs its platform test font");
        assert_eq!(mgr.font_revision(), r0.wrapping_add(1));
        assert_eq!(mgr.face_count(), 1);
        let data = std::fs::read(TEST_FONT_FILE).expect("test host needs its platform test font");
        mgr.load_font_bytes(data);
        assert_eq!(mgr.font_revision(), r0.wrapping_add(2));
    }
}

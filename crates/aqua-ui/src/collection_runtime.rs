use std::any::Any;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use aqua_reactive::Origin;

use crate::element::{Element, Key};
use crate::style::{Axis, LayoutStyle, Length, Paint, Style};
use crate::tree::{BoxContent, NodeKind, NodeSpec};
use crate::virtualization::{Edit, RowHint, RowTable, Sizing};

pub use crate::virtualization::{Change, RowHeight, RowRange};

#[derive(Debug, Clone, PartialEq)]
pub struct CollectionLayout {
    pub content_width: f32,
    pub column_widths: Vec<f32>,
}

pub type CollectionRowSources = Vec<(
    aqua_text::document::SelectionDocumentId,
    aqua_text::document::SelectionSource,
)>;

fn issue(next: &AtomicU64) -> u64 {
    next.try_update(Ordering::Relaxed, Ordering::Relaxed, |value| {
        value.checked_add(1)
    })
    .expect("invariant: a process never issues every 64-bit identity")
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct SnapshotLineage(u64);

impl SnapshotLineage {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(issue(&NEXT))
    }

    #[must_use]
    pub fn at(self, revision: u64) -> CollectionSnapshot {
        CollectionSnapshot {
            lineage: self,
            revision,
        }
    }
}

impl Default for SnapshotLineage {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct CollectionSnapshot {
    pub lineage: SnapshotLineage,
    pub revision: u64,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub struct SelectionBatchOwner(u64);

impl SelectionBatchOwner {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(issue(&NEXT))
    }
}

impl Default for SelectionBatchOwner {
    fn default() -> Self {
        Self::new()
    }
}

pub struct SelectionSourceBatch {
    id: u64,
    document: aqua_text::document::SelectionDocumentId,
    owner: SelectionBatchOwner,
    revision: u64,
    sources: std::sync::Arc<[aqua_text::document::SelectionSource]>,
}

impl SelectionSourceBatch {
    pub fn new(
        document: aqua_text::document::SelectionDocumentId,
        owner: SelectionBatchOwner,
        revision: u64,
        sources: std::sync::Arc<[aqua_text::document::SelectionSource]>,
    ) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self {
            id: issue(&NEXT),
            document,
            owner,
            revision,
            sources,
        }
    }

    pub fn identity(&self) -> u64 {
        self.id
    }
    pub fn document(&self) -> aqua_text::document::SelectionDocumentId {
        self.document
    }
    pub fn owner(&self) -> SelectionBatchOwner {
        self.owner
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn sources(&self) -> &[aqua_text::document::SelectionSource] {
        &self.sources
    }
}

#[derive(Default)]
pub struct CollectionRowRegistration {
    pub sources: CollectionRowSources,
    pub batches: Vec<std::sync::Arc<SelectionSourceBatch>>,
}

pub struct PreparedCollectionRow {
    pub element: Element,
    pub selection_sources: CollectionRowSources,
}

pub struct BatchedCollectionRow {
    pub element: Element,
    pub batches: Vec<std::sync::Arc<SelectionSourceBatch>>,
}

pub type CollectionPreparedWithBatches = (
    PreparedCollectionRow,
    Vec<std::sync::Arc<SelectionSourceBatch>>,
);

pub struct RowLease {
    _held: Box<dyn Any>,
}

impl RowLease {
    pub fn new(held: impl Any) -> Self {
        Self {
            _held: Box::new(held),
        }
    }
}

impl fmt::Debug for RowLease {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RowLease")
    }
}

pub struct CollectionRow {
    pub element: Element,
    pub registration: CollectionRowRegistration,
    pub lease: Option<RowLease>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionRole {
    List,
    Table,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollectionError {
    MissingRowFactory,
    MissingKeyFactory,
    DuplicateKey,
    DuplicateColumnId,
    InvalidSize(String),
    InvalidTrack(String),
    Validation(String),
    ChangeOutOfBounds {
        start: usize,
        end: usize,
        len: usize,
    },
    ChangedLength {
        expected: usize,
        actual: usize,
    },
    ChangedKey {
        index: usize,
    },
}

impl fmt::Display for CollectionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CollectionError::MissingRowFactory => write!(f, "collection: missing row factory"),
            CollectionError::MissingKeyFactory => write!(f, "collection: missing key factory"),
            CollectionError::DuplicateKey => write!(f, "collection: duplicate row key"),
            CollectionError::DuplicateColumnId => write!(f, "collection: duplicate column id"),
            CollectionError::InvalidSize(s) => write!(f, "collection: invalid size: {s}"),
            CollectionError::InvalidTrack(s) => write!(f, "collection: invalid track: {s}"),
            CollectionError::Validation(s) => write!(f, "collection: invalid source: {s}"),
            CollectionError::ChangeOutOfBounds { start, end, len } => write!(
                f,
                "collection: change of rows {start}..{end} lies outside {len} rows"
            ),
            CollectionError::ChangedLength { expected, actual } => write!(
                f,
                "collection: changes lead to {expected} rows but the source has {actual}"
            ),
            CollectionError::ChangedKey { index } => write!(
                f,
                "collection: updated row {index} has another key; splice it instead"
            ),
        }
    }
}

impl std::error::Error for CollectionError {}

pub trait CollectionSource {
    fn len(&self) -> usize;
    fn stable_indexed(&self) -> bool {
        false
    }
    fn width_sensitive(&self) -> bool {
        false
    }
    fn width_class(&self, width: f32) -> u32 {
        width.to_bits()
    }
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    fn key(&self, index: usize) -> Key;
    fn row_key(&self, index: usize) -> u64 {
        crate::tree::hash_key(self.key(index))
    }
    fn row_revision(&self, _index: usize) -> Option<u64> {
        None
    }
    fn row_height(&self, _index: usize) -> Option<RowHeight> {
        None
    }
    fn snapshot(&self) -> Option<CollectionSnapshot> {
        None
    }
    fn changes_since(&self, _revision: u64) -> Option<Vec<Change>> {
        None
    }
    fn layout(&self, available_width: f32) -> CollectionLayout;
    fn row(&self, index: usize, layout: &CollectionLayout) -> Element;
    fn prepare_row(
        &self,
        index: usize,
        layout: &CollectionLayout,
    ) -> Result<PreparedCollectionRow, CollectionError> {
        Ok(PreparedCollectionRow {
            element: self.row(index, layout),
            selection_sources: Vec::new(),
        })
    }
    fn prepare_row_with_batches(
        &self,
        index: usize,
        layout: &CollectionLayout,
    ) -> Result<CollectionPreparedWithBatches, CollectionError> {
        Ok((self.prepare_row(index, layout)?, Vec::new()))
    }
    fn mount_row(
        &self,
        index: usize,
        layout: &CollectionLayout,
    ) -> Result<CollectionRow, CollectionError> {
        let (prepared, batches) = self.prepare_row_with_batches(index, layout)?;
        Ok(CollectionRow {
            element: prepared.element,
            registration: CollectionRowRegistration {
                sources: prepared.selection_sources,
                batches,
            },
            lease: None,
        })
    }
    fn probe_row(
        &self,
        index: usize,
        layout: &CollectionLayout,
    ) -> Result<Element, CollectionError> {
        Ok(self.row(index, layout))
    }
    fn header(&self, layout: &CollectionLayout) -> Option<Element>;
    fn role(&self) -> CollectionRole;
    fn validate(&self) -> Result<(), CollectionError>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FollowMode {
    #[default]
    Normal,
    Tail,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FollowState {
    #[default]
    Normal,
    Tail {
        is_following: bool,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CollectionViewport {
    pub visible: RowRange,
    pub mounted: RowRange,
    pub scroll_y: f32,
    pub viewport_height: f32,
    pub distance_from_start: f32,
    pub distance_from_end: f32,
    pub follow_state: FollowState,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CollectionRevealAlignment {
    #[default]
    Nearest,
    Start,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorEdge {
    Start,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CollectionAnchor {
    pub row: u64,
    pub edge: AnchorEdge,
    pub offset: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HeightIntent {
    Natural,
    Fraction(f32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CollectionWork {
    pub keys_read: u64,
    pub heights_written: u64,
    pub rows_built: u64,
    pub rows_measured: u64,
}

pub struct CollectionDescriptor {
    pub origin: Origin,
    pub source: Rc<dyn CollectionSource>,
    pub styles: Vec<Style>,
    pub virtualized: bool,
    pub estimated_row_height: f32,
    pub overscan: usize,
    pub overscan_pixels: Option<f32>,
    pub on_viewport: Option<Rc<dyn Fn(CollectionViewport)>>,
    pub initial_height: Option<Rc<dyn Fn(usize) -> f32>>,
    pub fixed_row_height: bool,
    pub measured_uniform_rows: bool,
    pub width_probe: Option<usize>,
    pub shape_epoch: Option<u64>,
}

impl CollectionDescriptor {
    #[track_caller]
    pub fn new(
        source: Rc<dyn CollectionSource>,
        styles: Vec<Style>,
        virtualized: bool,
        estimated_row_height: f32,
        overscan: usize,
    ) -> Self {
        Self {
            source,
            styles,
            virtualized,
            estimated_row_height,
            overscan,
            origin: Origin::here(),
            overscan_pixels: None,
            on_viewport: None,
            initial_height: None,
            fixed_row_height: false,
            measured_uniform_rows: false,
            width_probe: None,
            shape_epoch: None,
        }
    }
}

impl Clone for CollectionDescriptor {
    fn clone(&self) -> Self {
        Self {
            origin: self.origin,
            source: Rc::clone(&self.source),
            styles: self.styles.clone(),
            virtualized: self.virtualized,
            estimated_row_height: self.estimated_row_height,
            overscan: self.overscan,
            overscan_pixels: self.overscan_pixels,
            on_viewport: self.on_viewport.clone(),
            initial_height: self.initial_height.clone(),
            fixed_row_height: self.fixed_row_height,
            measured_uniform_rows: self.measured_uniform_rows,
            width_probe: self.width_probe,
            shape_epoch: self.shape_epoch,
        }
    }
}

impl fmt::Debug for CollectionDescriptor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CollectionDescriptor")
            .field("rows", &self.source.len())
            .field("styles", &self.styles.len())
            .field("virtualized", &self.virtualized)
            .field("estimated_row_height", &self.estimated_row_height)
            .field("overscan", &self.overscan)
            .finish()
    }
}

pub fn validate_snapshot(source: &dyn CollectionSource) -> Result<usize, CollectionError> {
    source.validate()?;
    if source.stable_indexed() {
        return Ok(0);
    }
    let len = source.len();
    if len == 0 {
        return Ok(0);
    }
    let mut seen = std::collections::HashSet::with_capacity(len);
    for i in 0..len {
        let k = source.row_key(i);
        if !seen.insert(k) {
            return Err(CollectionError::DuplicateKey);
        }
    }
    Ok(len)
}

pub fn validate_descriptor(desc: &CollectionDescriptor) -> Result<(), CollectionError> {
    if desc
        .width_probe
        .is_some_and(|index| index >= desc.source.len())
    {
        return Err(CollectionError::Validation(
            "width probe index is out of bounds".into(),
        ));
    }
    if desc.measured_uniform_rows && (desc.fixed_row_height || desc.initial_height.is_some()) {
        return Err(CollectionError::Validation(
            "measured uniform rows cannot use fixed or per-row initial heights".into(),
        ));
    }
    if !(desc.estimated_row_height.is_finite() && desc.estimated_row_height > 0.0) {
        return Err(CollectionError::InvalidSize(format!(
            "estimated_row_height must be finite and positive, got {}",
            desc.estimated_row_height
        )));
    }
    if desc
        .overscan_pixels
        .is_some_and(|value| !value.is_finite() || value < 0.0)
    {
        return Err(CollectionError::InvalidSize(
            "overscan_pixels must be finite and non-negative".into(),
        ));
    }
    Ok(())
}

#[must_use]
pub fn container_style(desc: &CollectionDescriptor) -> (LayoutStyle, Paint) {
    let mut layout = LayoutStyle {
        axis: Axis::Column,
        ..Default::default()
    };
    let mut paint = Paint::default();
    for s in &desc.styles {
        s.apply_to(&mut layout, &mut paint);
    }
    if desc.virtualized {
        if layout.height == crate::style::Extent::Length(Length::Auto) {
            layout.height = crate::style::Extent::Length(Length::Pct(100.0));
        }
        if layout.width == crate::style::Extent::Length(Length::Auto) {
            layout.width = crate::style::Extent::Length(Length::Pct(100.0));
        }
    }
    (layout, paint)
}

#[must_use]
pub fn shell_style(desc: &CollectionDescriptor) -> (LayoutStyle, Paint) {
    let (mut layout, paint) = container_style(desc);
    if desc.source.role() == CollectionRole::List {
        layout.gap = crate::style::Spacing::ZERO;
        layout.row_gap = None;
    }
    (layout, paint)
}

pub fn body_gap(desc: &CollectionDescriptor) -> Result<f32, CollectionError> {
    let (layout, _) = container_style(desc);
    match layout.row_gap.unwrap_or(layout.gap) {
        crate::style::Spacing::Px(gap) if gap.is_finite() && gap >= 0.0 => Ok(gap),
        crate::style::Spacing::Px(gap) => Err(CollectionError::Validation(format!(
            "collection row gap must be finite and non-negative, got {gap}"
        ))),
        crate::style::Spacing::Pct(pct) => Err(CollectionError::Validation(format!(
            "collection row gap must be px: {pct}% has no referent in a virtualized body"
        ))),
    }
}

pub const INITIAL_AVAILABLE_WIDTH: f32 = 800.0;
const REALIZED_WINDOW_HYSTERESIS: f32 = 0.25;
const LAYOUT_ROUNDING: f64 = 1.0;

pub fn spacer_spec(height: f32) -> NodeSpec {
    let style = LayoutStyle {
        height: crate::style::Extent::Length(Length::Px(height.max(0.0))),
        flex_shrink: 0.0,
        flex_grow: 0.0,
        ..Default::default()
    };
    NodeSpec::new(NodeKind::Box(BoxContent::default()), style)
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Edge {
    Start,
    End,
    Fit,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Anchor {
    row: u64,
    edge: Edge,
    offset: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Succession {
    Unnumbered,
    FirstNumbered,
    Unchanged,
    Revised { since: u64 },
    Replaced,
}

impl Succession {
    fn between(ours: Option<CollectionSnapshot>, theirs: Option<CollectionSnapshot>) -> Self {
        match (ours, theirs) {
            (_, None) => Self::Unnumbered,
            (None, Some(_)) => Self::FirstNumbered,
            (Some(ours), Some(theirs)) if ours == theirs => Self::Unchanged,
            (Some(ours), Some(theirs)) if ours.lineage == theirs.lineage => Self::Revised {
                since: ours.revision,
            },
            (Some(_), Some(_)) => Self::Replaced,
        }
    }

    fn changes(self, source: &dyn CollectionSource) -> Option<Vec<Change>> {
        match self {
            Self::Unchanged => Some(Vec::new()),
            Self::Revised { since } => source.changes_since(since),
            Self::Unnumbered | Self::FirstNumbered | Self::Replaced => None,
        }
    }

    fn revised_rows(self) -> Revised {
        match self {
            Self::Replaced => Revised::Everything,
            Self::Unnumbered | Self::FirstNumbered | Self::Unchanged | Self::Revised { .. } => {
                Revised::Unknown
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Revised {
    Everything,
    Unknown,
    Rows(HashSet<u64>),
}

pub struct CollectionState {
    desc: CollectionDescriptor,
    table: RowTable,
    known: HashMap<u64, usize>,
    snapshot: Option<CollectionSnapshot>,
    viewport_w: f32,
    viewport_h: f32,
    lead: f64,
    trail: f64,
    scroll_x: f32,
    anchor: Option<Anchor>,
    follow_state: FollowState,
    pinned: Option<u64>,
    mounted: RowRange,
    plan: CollectionLayout,
    reported_viewport: Option<CollectionViewport>,
    withheld: bool,
    uniform_measured: bool,
    keys_read: u64,
}

fn declared_sizing(desc: &CollectionDescriptor) -> Sizing {
    if desc.fixed_row_height || desc.measured_uniform_rows {
        Sizing::Uniform(desc.estimated_row_height)
    } else {
        Sizing::Each
    }
}

fn row_hint(desc: &CollectionDescriptor, index: usize) -> Result<RowHint, CollectionError> {
    let hint = match (desc.source.row_height(index), &desc.initial_height) {
        (Some(height), _) => RowHint::Supplied(height),
        (None, Some(initial)) => RowHint::Fallback(initial(index)),
        (None, None) => RowHint::Fallback(desc.estimated_row_height),
    };
    let px = match hint {
        RowHint::Supplied(height) => height.px(),
        RowHint::Fallback(px) => px,
    };
    if px.is_finite() && px >= 0.0 {
        Ok(hint)
    } else {
        Err(CollectionError::InvalidSize(format!(
            "invalid height {px} at row {index}"
        )))
    }
}

fn check_indexed(desc: &CollectionDescriptor) -> Result<(), CollectionError> {
    if !desc.virtualized || desc.initial_height.is_some() {
        return Err(CollectionError::Validation(
            "stable indexed collections require virtualization and a uniform initial height".into(),
        ));
    }
    Ok(())
}

impl CollectionState {
    pub fn new(desc: CollectionDescriptor) -> Result<Self, CollectionError> {
        validate_descriptor(&desc)?;
        desc.source.validate()?;
        let gap = body_gap(&desc)?;
        let sizing = declared_sizing(&desc);
        let len = desc.source.len();
        let mut keys_read = 0;
        let table = if desc.source.stable_indexed() {
            check_indexed(&desc)?;
            RowTable::indexed(len, desc.estimated_row_height, gap, sizing)
        } else {
            let mut table = RowTable::keyed(gap, sizing);
            let edit = Edit::from_changes(
                0,
                &[Change::Splice {
                    at: 0,
                    removed: 0,
                    inserted: len,
                }],
            )?;
            table.edit(
                &edit,
                true,
                |index| {
                    keys_read += 1;
                    desc.source.row_key(index)
                },
                |index| row_hint(&desc, index),
            )?;
            table
        };
        Ok(Self {
            plan: desc.source.layout(INITIAL_AVAILABLE_WIDTH),
            snapshot: desc.source.snapshot(),
            desc,
            table,
            known: HashMap::new(),
            viewport_w: 0.0,
            viewport_h: 0.0,
            lead: 0.0,
            trail: 0.0,
            scroll_x: 0.0,
            anchor: None,
            follow_state: FollowState::Normal,
            pinned: None,
            mounted: RowRange::empty(0),
            reported_viewport: None,
            withheld: false,
            uniform_measured: false,
            keys_read,
        })
    }

    pub fn refresh(&mut self, desc: CollectionDescriptor) -> Result<(), CollectionError> {
        self.adopt(desc).map(|_| ())
    }

    pub(crate) fn adopt(&mut self, desc: CollectionDescriptor) -> Result<Revised, CollectionError> {
        validate_descriptor(&desc)?;
        let indexed = desc.source.stable_indexed();
        if self.table.is_indexed() != indexed {
            return Err(CollectionError::Validation(
                "cannot change collection indexing mode during refresh".into(),
            ));
        }
        let gap = body_gap(&desc)?;
        let succession = Succession::between(self.snapshot, desc.source.snapshot());
        let revised = if self.keeps_shape(&desc) {
            Revised::Unknown
        } else if indexed {
            check_indexed(&desc)?;
            desc.source.validate()?;
            self.adopt_indexed(&desc, succession)?;
            self.reported_viewport = None;
            succession.revised_rows()
        } else {
            desc.source.validate()?;
            self.adopt_keyed(&desc, succession)?
        };
        self.table.set_gap(gap);
        self.adopt_sizing(&desc, &revised);
        self.snapshot = desc.source.snapshot();
        self.desc = desc;
        Ok(revised)
    }

    fn keeps_shape(&self, desc: &CollectionDescriptor) -> bool {
        desc.source.snapshot().is_none()
            && desc.shape_epoch.is_some()
            && self.desc.shape_epoch == desc.shape_epoch
            && self.len() == desc.source.len()
            && self.desc.initial_height.is_some() == desc.initial_height.is_some()
    }

    fn adopt_sizing(&mut self, desc: &CollectionDescriptor, revised: &Revised) {
        let first_row_kept = match revised {
            Revised::Everything | Revised::Unknown => false,
            Revised::Rows(rows) => self
                .table
                .key_at(0)
                .is_some_and(|first| !rows.contains(&first)),
        };
        let sizing = match (self.table.sizing(), declared_sizing(desc)) {
            (measured @ Sizing::Uniform(_), Sizing::Uniform(_))
                if desc.measured_uniform_rows && self.uniform_measured =>
            {
                self.uniform_measured = first_row_kept;
                measured
            }
            (_, declared) => {
                self.uniform_measured = false;
                declared
            }
        };
        self.table.set_sizing(sizing);
    }

    fn adopt_indexed(
        &mut self,
        desc: &CollectionDescriptor,
        succession: Succession,
    ) -> Result<(), CollectionError> {
        if desc.estimated_row_height != self.desc.estimated_row_height {
            return Err(CollectionError::Validation(
                "stable indexed collection geometry changed".into(),
            ));
        }
        let len = desc.source.len();
        let top = self.scroll_top();
        self.known.retain(|_, index| *index < len);
        if succession == Succession::Replaced {
            self.keys_read += self.known.len() as u64;
            self.known
                .retain(|key, index| desc.source.row_key(*index) == *key);
            self.table.resize(0);
        }
        self.table.resize(len);
        self.mounted.start = self.mounted.start.min(len);
        self.mounted.end = self.mounted.end.min(len);
        if self
            .anchor
            .is_some_and(|anchor| !self.known.contains_key(&anchor.row))
        {
            self.anchor = None;
            if len > 0 {
                self.anchor_with(top, |state, index| {
                    state.read_key(desc.source.as_ref(), index)
                });
            }
        }
        Ok(())
    }

    fn adopt_keyed(
        &mut self,
        desc: &CollectionDescriptor,
        succession: Succession,
    ) -> Result<Revised, CollectionError> {
        let source = desc.source.as_ref();
        let len = source.len();
        let mut keys_read = 0;
        let mut read = |index: usize| {
            keys_read += 1;
            source.row_key(index)
        };
        let old_len = self.table.len();
        let reading = self.reading_rows();
        let top = self.scroll_top();
        let (edit, revised) = match &succession.changes(source) {
            Some(changes) => {
                let edit = Edit::from_changes(old_len, changes)?;
                if edit.len() != len {
                    return Err(CollectionError::ChangedLength {
                        expected: edit.len(),
                        actual: len,
                    });
                }
                let rows = self
                    .table
                    .edit(&edit, true, &mut read, |index| row_hint(desc, index))?;
                (edit, Revised::Rows(rows))
            }
            None => {
                let (edit, keys) = self.table.difference(len, &mut read);
                let first = edit.first_added().unwrap_or(0);
                let hints = (0..len)
                    .map(|index| row_hint(desc, index))
                    .collect::<Result<Vec<_>, _>>()?;
                let any_row_revised = succession != Succession::Unnumbered;
                self.table.edit(
                    &edit,
                    any_row_revised,
                    |index| keys[index - first],
                    |index| Ok(hints[index]),
                )?;
                for (index, hint) in hints.into_iter().enumerate() {
                    self.table.hint(index, hint, any_row_revised);
                }
                if succession == Succession::Replaced {
                    self.table.show_all();
                }
                (edit, succession.revised_rows())
            }
        };
        self.keys_read += keys_read;
        if !matches!(revised, Revised::Rows(_)) || edit.reshapes(old_len) {
            self.reported_viewport = None;
        }
        self.mounted = edit.moved(self.mounted);
        if self
            .pinned
            .is_some_and(|key| self.table.index_of(key).is_none())
        {
            self.pinned = None;
        }
        if self
            .anchor
            .is_some_and(|anchor| self.table.index_of(anchor.row).is_none())
        {
            self.anchor = reading
                .into_iter()
                .find(|(key, _)| self.table.index_of(*key).is_some())
                .map(|(row, offset)| Anchor {
                    row,
                    edge: Edge::Start,
                    offset,
                });
            if self.anchor.is_none() {
                self.anchor_at(top);
            }
        }
        Ok(revised)
    }

    fn reading_rows(&self) -> Vec<(u64, f64)> {
        let len = self.len();
        if self.anchor.is_none() || len == 0 {
            return Vec::new();
        }
        let top = self.scroll_top() - self.lead;
        let first = self.table.index_at(top.max(0.0)).min(len - 1);
        let last = self
            .table
            .index_at(top.max(0.0) + f64::from(self.viewport_h.max(0.0)))
            .min(len - 1);
        (first..=last)
            .filter_map(|index| {
                let key = self.table.key_at(index)?;
                Some((key, top - self.table.offset_of(index)))
            })
            .collect()
    }

    fn read_key(&mut self, source: &dyn CollectionSource, index: usize) -> u64 {
        self.keys_read += 1;
        let key = source.row_key(index);
        self.known.insert(key, index);
        key
    }

    pub(crate) fn key_at(&mut self, index: usize) -> Result<u64, CollectionError> {
        if let Some(key) = self.table.key_at(index) {
            return Ok(key);
        }
        self.keys_read += 1;
        let key = self.desc.source.row_key(index);
        match self.known.insert(key, index) {
            Some(other) if other != index => Err(CollectionError::DuplicateKey),
            _ => Ok(key),
        }
    }

    #[must_use]
    pub fn index_of(&self, key: u64) -> Option<usize> {
        match self.table.is_indexed() {
            true => self.known.get(&key).copied(),
            false => self.table.index_of(key),
        }
    }

    #[must_use]
    pub fn descriptor(&self) -> &CollectionDescriptor {
        &self.desc
    }

    #[must_use]
    pub fn snapshot(&self) -> Option<CollectionSnapshot> {
        self.snapshot
    }

    #[must_use]
    pub fn plan(&self) -> &CollectionLayout {
        &self.plan
    }

    #[must_use]
    pub fn viewport_width(&self) -> f32 {
        self.viewport_w
    }

    #[must_use]
    pub fn viewport_height(&self) -> f32 {
        self.viewport_h
    }

    #[must_use]
    pub(crate) fn keys_read(&self) -> u64 {
        self.keys_read
    }

    #[must_use]
    pub(crate) fn items_compared(&self) -> usize {
        self.table.compared()
    }

    #[must_use]
    pub(crate) fn heights_written(&self) -> u64 {
        self.table.writes()
    }

    pub fn set_viewport(&mut self, w: f32, h: f32) -> bool {
        let width_changed = (w - self.viewport_w).abs() > f32::EPSILON;
        if width_changed && self.viewport_w > 0.0 {
            self.uniform_measured = false;
            self.table.change_width();
        }
        self.viewport_w = w;
        self.viewport_h = h;
        self.report_viewport();
        if width_changed && w > 0.0 {
            self.plan = self.desc.source.layout(w);
            true
        } else {
            false
        }
    }

    pub(crate) fn set_viewport_height(&mut self, h: f32) {
        self.viewport_h = h;
    }

    pub(crate) fn set_lead(&mut self, lead: f64) {
        if lead.is_finite() {
            self.lead = lead;
        }
    }

    pub(crate) fn settle_limit(&mut self, committed: f32) {
        self.trail = 0.0;
        let rounded = f64::from(committed) - self.scroll_limit();
        if committed > 0.0 && rounded.abs() <= LAYOUT_ROUNDING {
            self.trail = rounded;
        }
    }

    pub(crate) fn fits(&self) -> bool {
        self.lead + self.table.total() <= f64::from(self.viewport_h)
    }

    #[must_use]
    pub fn follow_state(&self) -> FollowState {
        self.follow_state
    }

    #[must_use]
    pub fn is_following_tail(&self) -> bool {
        matches!(self.follow_state, FollowState::Tail { is_following: true })
    }

    pub fn set_follow_mode(&mut self, mode: FollowMode) {
        let top = self.scroll_top();
        self.follow_state = match mode {
            FollowMode::Normal => FollowState::Normal,
            FollowMode::Tail => FollowState::Tail { is_following: true },
        };
        self.anchor_at(top);
        self.report_viewport();
    }

    pub fn pause_following_tail(&mut self) {
        if self.stop_following() {
            self.report_viewport();
        }
    }

    fn stop_following(&mut self) -> bool {
        if !self.is_following_tail() {
            return false;
        }
        let top = self.scroll_top();
        self.follow_state = FollowState::Tail {
            is_following: false,
        };
        self.anchor_at(top);
        true
    }

    pub fn settle_following(&mut self) -> bool {
        let at_end = self.viewport_h.is_finite()
            && self.viewport_h > 0.0
            && self.scroll_top() >= self.scroll_limit() - 1.0;
        if at_end
            && self.follow_state
                == (FollowState::Tail {
                    is_following: false,
                })
        {
            self.follow_state = FollowState::Tail { is_following: true };
            self.report_viewport();
            true
        } else {
            false
        }
    }

    pub fn scroll_to(&mut self, x: f32, y: f32) {
        if y.is_finite() && f64::from(y) < self.scroll_limit() {
            self.stop_following();
        }
        self.set_scroll(x, y);
    }

    pub fn set_scroll(&mut self, x: f32, y: f32) {
        if x.is_finite() {
            self.scroll_x = x;
        }
        if y.is_finite() && y != self.scroll().1 {
            if f64::from(y) < self.scroll_limit() {
                self.stop_following();
            }
            self.anchor_at(f64::from(y));
        }
        self.report_viewport();
    }

    fn anchor_at(&mut self, top: f64) {
        self.anchor_with(top, Self::known_key);
    }

    fn known_key(&mut self, index: usize) -> u64 {
        self.table.key_at(index).unwrap_or_else(|| {
            let source = Rc::clone(&self.desc.source);
            self.read_key(source.as_ref(), index)
        })
    }

    fn anchor_with(&mut self, top: f64, key_of: impl FnOnce(&mut Self, usize) -> u64) {
        let Some(last) = self.table.len().checked_sub(1) else {
            self.anchor = None;
            return;
        };
        let limit = self.scroll_limit();
        let (index, edge, offset) = if limit > 0.0 && top >= limit && self.viewport_h > 0.0 {
            (last, Edge::End, 0.0)
        } else {
            let index = self.table.index_at((top - self.lead).max(0.0)).min(last);
            (
                index,
                Edge::Start,
                top - self.lead - self.table.offset_of(index),
            )
        };
        self.anchor = Some(Anchor {
            row: key_of(self, index),
            edge,
            offset,
        });
    }

    pub(crate) fn first_visible(&self, top: f64) -> Option<usize> {
        let last = self.table.len().checked_sub(1)?;
        let index = self.table.index_at((top - self.lead).max(0.0)).min(last);
        Some(match self.mounted.end.checked_sub(1) {
            Some(end) if !self.mounted.is_empty() => index.clamp(self.mounted.start, end),
            _ => index,
        })
    }

    pub(crate) fn ends_above(&self, index: usize, top: f64) -> bool {
        index + 1 < self.len()
            && top - self.lead > self.table.offset_of(index) + self.table.stride(index)
    }

    pub(crate) fn rest_on(&mut self, index: usize, top: f64) {
        self.anchor = Some(Anchor {
            row: self.known_key(index),
            edge: Edge::Start,
            offset: top - self.lead - self.table.offset_of(index),
        });
    }

    fn scroll_limit(&self) -> f64 {
        (self.lead + self.table.total() + self.trail - f64::from(self.viewport_h.max(0.0))).max(0.0)
    }

    fn scroll_top(&self) -> f64 {
        let limit = self.scroll_limit();
        if self.is_following_tail() {
            return limit;
        }
        let Some((anchor, index)) = self
            .anchor
            .and_then(|anchor| Some((anchor, self.index_of(anchor.row)?)))
        else {
            return 0.0;
        };
        let start = self.lead + self.table.offset_of(index);
        let stride = self.table.stride(index);
        let end = start + stride
            - f64::from(self.table.gap()) * f64::from(self.table.shown(index))
            - f64::from(self.viewport_h.max(0.0));
        let top = match anchor.edge {
            Edge::Start => start + anchor.offset.min(stride),
            Edge::End => end + anchor.offset,
            Edge::Fit => end.min(start),
        };
        top.clamp(0.0, limit)
    }

    pub(crate) fn at_end(&self) -> bool {
        self.scroll_top() >= self.scroll_limit()
    }

    pub(crate) fn focus(&self) -> Option<usize> {
        let last = self.len().checked_sub(1)?;
        if self.is_following_tail() {
            return Some(last);
        }
        Some(
            self.anchor
                .and_then(|anchor| self.index_of(anchor.row))
                .unwrap_or(0),
        )
    }

    #[must_use]
    pub fn scroll(&self) -> (f32, f32) {
        (self.scroll_x, self.scroll_top() as f32)
    }

    #[must_use]
    pub fn anchor(&self) -> Option<CollectionAnchor> {
        let anchor = self.anchor?;
        Some(CollectionAnchor {
            row: anchor.row,
            edge: match anchor.edge {
                Edge::Start => AnchorEdge::Start,
                Edge::End | Edge::Fit => AnchorEdge::End,
            },
            offset: anchor.offset as f32,
        })
    }

    pub fn anchor_to(&mut self, anchor: CollectionAnchor) -> bool {
        if self.index_of(anchor.row).is_none() || !anchor.offset.is_finite() {
            return false;
        }
        self.stop_following();
        self.anchor = Some(Anchor {
            row: anchor.row,
            edge: match anchor.edge {
                AnchorEdge::Start => Edge::Start,
                AnchorEdge::End => Edge::End,
            },
            offset: f64::from(anchor.offset),
        });
        self.report_viewport();
        true
    }

    pub fn reveal_index(&mut self, index: usize) -> bool {
        self.reveal_index_aligned(index, CollectionRevealAlignment::Nearest)
    }

    pub fn reveal_index_aligned(
        &mut self,
        index: usize,
        alignment: CollectionRevealAlignment,
    ) -> bool {
        let current = self.scroll().1;
        let Some(target) = self.reveal_target_at(index, alignment, current) else {
            return false;
        };
        let edge = match alignment {
            CollectionRevealAlignment::Start => Edge::Start,
            CollectionRevealAlignment::End => Edge::End,
            CollectionRevealAlignment::Nearest if target == current => return true,
            CollectionRevealAlignment::Nearest
                if self.lead + self.table.offset_of(index) < f64::from(current) =>
            {
                Edge::Start
            }
            CollectionRevealAlignment::Nearest => Edge::Fit,
        };
        self.set_scroll(self.scroll_x, target);
        if !self.is_following_tail() {
            self.anchor = Some(Anchor {
                row: self.known_key(index),
                edge,
                offset: 0.0,
            });
        }
        true
    }

    #[must_use]
    pub fn reveal_target_at(
        &self,
        index: usize,
        alignment: CollectionRevealAlignment,
        scroll_y: f32,
    ) -> Option<f32> {
        if index >= self.len()
            || !self.viewport_h.is_finite()
            || self.viewport_h <= 0.0
            || (self.desc.measured_uniform_rows && !self.uniform_measured)
            || !scroll_y.is_finite()
        {
            return None;
        }
        let top = (self.lead + self.table.offset_of(index)) as f32;
        let bottom = (self.lead + self.table.offset_of(index + 1)) as f32 - self.table.gap();
        let height = self.viewport_h.max(0.0);
        let target = match alignment {
            CollectionRevealAlignment::Start => top,
            CollectionRevealAlignment::End => bottom - height,
            CollectionRevealAlignment::Nearest if top < scroll_y => top,
            CollectionRevealAlignment::Nearest if bottom > scroll_y + height => {
                (bottom - height).min(top)
            }
            CollectionRevealAlignment::Nearest => scroll_y,
        };
        Some(target.clamp(0.0, self.scroll_limit() as f32))
    }

    pub fn set_pinned_key(&mut self, key: Option<u64>) {
        self.pinned = key;
    }

    #[must_use]
    pub fn pinned_key(&self) -> Option<u64> {
        self.pinned
    }

    pub fn note_measured(&mut self, index: usize, h: f32, mt: f32, mb: f32) -> bool {
        self.note(index, RowHeight::Measured(h), (mt, mb))
    }

    pub fn remember_height(&mut self, index: usize, height: f32) -> bool {
        self.note(index, RowHeight::Remembered(height), (0.0, 0.0))
    }

    fn note(&mut self, index: usize, height: RowHeight, margins: (f32, f32)) -> bool {
        if self.desc.fixed_row_height || index >= self.len() {
            return false;
        }
        if !self.desc.measured_uniform_rows {
            return self.table.record(index, height, margins);
        }
        let stride = height.px() + margins.0 + margins.1;
        if self.uniform_measured
            || index != 0
            || !stride.is_finite()
            || height.px() < 0.0
            || stride + self.table.gap() < 0.0
        {
            return false;
        }
        self.uniform_measured = true;
        self.table.set_sizing(Sizing::Uniform(stride))
    }

    pub(crate) fn wants_measure(&self, index: usize) -> bool {
        !self.desc.fixed_row_height
            && (!self.desc.measured_uniform_rows || (index == 0 && !self.uniform_measured))
    }

    pub(crate) fn wants_uniform_probe(&self) -> bool {
        self.desc.virtualized
            && self.desc.measured_uniform_rows
            && !self.uniform_measured
            && !self.is_empty()
    }

    #[must_use]
    pub fn row_height(&self, index: usize) -> Option<RowHeight> {
        (index < self.len()).then(|| self.table.height(index))
    }

    pub fn set_height_intent(&mut self, row: u64, intent: HeightIntent) -> bool {
        let fraction = match intent {
            HeightIntent::Natural => 1.0,
            HeightIntent::Fraction(fraction) if (0.0..=1.0).contains(&fraction) => fraction,
            HeightIntent::Fraction(_) => return false,
        };
        let Some(index) = self.index_of(row) else {
            return false;
        };
        self.table.show(index, fraction)
    }

    pub(crate) fn shown(&self, index: usize) -> f32 {
        self.table.shown(index)
    }

    pub(crate) fn natural_stride(&self, index: usize) -> f64 {
        self.table.natural_stride(index)
    }

    #[must_use]
    pub fn total_height(&self) -> f32 {
        self.table.total() as f32
    }

    #[must_use]
    pub fn offset_of(&self, index: usize) -> f32 {
        self.table.offset_of(index) as f32
    }

    pub(crate) fn exact_offset_of(&self, index: usize) -> f64 {
        self.table.offset_of(index)
    }

    pub(crate) fn exact_total(&self) -> f64 {
        self.table.total()
    }

    #[must_use]
    pub fn gap(&self) -> f32 {
        self.table.gap()
    }

    #[must_use]
    pub fn mounted(&self) -> RowRange {
        self.mounted
    }

    #[must_use]
    pub fn desired_window(&self) -> RowRange {
        let len = self.len();
        if len == 0 {
            return RowRange::empty(0);
        }
        if !self.desc.virtualized {
            return RowRange { start: 0, end: len };
        }
        let sized = self.viewport_h.is_finite() && self.viewport_h > 0.0;
        if !sized {
            let end = self.desc.overscan.saturating_mul(2).saturating_add(1);
            return RowRange {
                start: 0,
                end: end.min(len),
            };
        }
        let Some(pixels) = self.desc.overscan_pixels else {
            let visible = self.visible_window();
            return RowRange {
                start: visible.start.saturating_sub(self.desc.overscan),
                end: visible.end.saturating_add(self.desc.overscan).min(len),
            };
        };
        let needed = self.pixel_window(pixels);
        let held = self.mounted;
        if held.is_empty() || held.end > len {
            return needed;
        }
        let hysteresis = pixels * REALIZED_WINDOW_HYSTERESIS;
        let ceiling = self.pixel_window(pixels + 2.0 * hysteresis);
        let expanded = self.pixel_window(pixels + hysteresis);
        let start = match held.start >= ceiling.start && held.start <= needed.start {
            true => held.start,
            false => expanded.start,
        };
        let end = match held.end <= ceiling.end && held.end >= needed.end {
            true => held.end,
            false => expanded.end,
        };
        RowRange { start, end }
    }

    fn visible_window(&self) -> RowRange {
        let Some(last) = self.len().checked_sub(1) else {
            return RowRange::empty(0);
        };
        let top = (self.scroll_top() - self.lead).max(0.0);
        let bottom = self.scroll_top() - self.lead + f64::from(self.viewport_h);
        RowRange {
            start: self.table.index_at(top).min(last),
            end: self.table.index_at(bottom.max(0.0)).min(last) + 1,
        }
    }

    fn pixel_window(&self, pixels: f32) -> RowRange {
        let len = self.len();
        let top = self.scroll_top() - self.lead;
        let first = self
            .table
            .index_at((top - f64::from(pixels)).max(0.0))
            .min(len - 1);
        let bottom = top + f64::from(self.viewport_h) + f64::from(pixels);
        let end = self
            .table
            .index_at(bottom.max(0.0))
            .saturating_add(1)
            .min(len);
        RowRange {
            start: first,
            end: end.max(first + 1),
        }
    }

    #[must_use]
    pub fn mounted_runs(&self, window: RowRange) -> Vec<RowRange> {
        let mut runs = vec![window];
        if self.wants_uniform_probe() && !window.contains(0) {
            runs.push(RowRange { start: 0, end: 1 });
        }
        if let Some(index) = self.pinned.and_then(|key| self.index_of(key))
            && !runs.iter().any(|range| range.contains(index))
        {
            runs.push(RowRange {
                start: index,
                end: index + 1,
            });
        }
        runs.sort_by_key(|run| run.start);
        runs
    }

    pub fn set_mounted(&mut self, window: RowRange) {
        self.mounted = window;
        if self.table.is_indexed() {
            let pinned = self.pinned;
            let anchor = self.anchor.map(|anchor| anchor.row);
            self.known.retain(|key, index| {
                window.contains(*index) || Some(*key) == pinned || Some(*key) == anchor
            });
        }
        self.report_viewport();
    }

    pub(crate) fn withhold_reports(&mut self) {
        self.withheld = true;
    }

    pub(crate) fn publish(&mut self) {
        self.withheld = false;
        self.report_viewport();
    }

    fn report_viewport(&mut self) {
        if self.withheld || !self.viewport_h.is_finite() || self.viewport_h <= 0.0 {
            return;
        }
        let limit = self.scroll_limit();
        let top = self.scroll_top();
        let report = CollectionViewport {
            visible: self.visible_window(),
            mounted: self.mounted,
            scroll_y: top as f32,
            viewport_height: self.viewport_h,
            distance_from_start: top as f32,
            distance_from_end: (limit - top) as f32,
            follow_state: self.follow_state,
        };
        if self.reported_viewport != Some(report) {
            self.reported_viewport = Some(report);
            if let Some(callback) = &self.desc.on_viewport {
                callback(report);
            }
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.table.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

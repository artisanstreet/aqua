pub use crate::collection_runtime::{
    AnchorEdge, BatchedCollectionRow, Change, CollectionAnchor, CollectionDescriptor,
    CollectionError, CollectionLayout, CollectionRevealAlignment, CollectionRole, CollectionRow,
    CollectionRowRegistration, CollectionSnapshot, CollectionSource, CollectionViewport,
    CollectionWork, FollowMode, FollowState, HeightIntent, PreparedCollectionRow, RowHeight,
    RowLease, SelectionBatchOwner, SelectionSourceBatch, SnapshotLineage,
};

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use aqua_core::Role;
use aqua_reactive::Origin;
use taffy::style::{AlignSelf, JustifyContent};

use crate::element::{self, Element, Key, NumberArg, Text};
use crate::style::{Axis, Length, Style};

type ElementFactory<T> = Box<dyn Fn(&T) -> Element>;
type PreparedFactory<T> =
    Box<dyn Fn(&T) -> Result<crate::collection_runtime::PreparedCollectionRow, CollectionError>>;
type BatchedFactory<T> = Box<dyn Fn(&T) -> Result<BatchedCollectionRow, CollectionError>>;
type WidthBatchedFactory<T> =
    Box<dyn Fn(&T, &CollectionLayout) -> Result<BatchedCollectionRow, CollectionError>>;
type WidthClass = Box<dyn Fn(f32) -> f32>;
type RowFact<T, F> = Box<dyn Fn(&T) -> F>;
type LeasedFactory<T> =
    Box<dyn Fn(&T, &CollectionLayout) -> Result<CollectionRow, CollectionError>>;

enum RowKeys<T> {
    Typed(RowFact<T, u64>),
    Adapted(RowFact<T, Key>),
}

impl<T> RowKeys<T> {
    fn key(&self, item: &T) -> Key {
        match self {
            Self::Typed(key) => Key::U64(key(item)),
            Self::Adapted(key) => key(item),
        }
    }

    fn row_key(&self, item: &T) -> u64 {
        match self {
            Self::Typed(key) => key(item),
            Self::Adapted(key) => crate::tree::hash_key(key(item)),
        }
    }
}

struct Snapshot<T> {
    items: Rc<Vec<T>>,
    keys: Option<RowKeys<T>>,
    revision: Option<RowFact<T, Option<u64>>>,
    height: Option<RowFact<T, RowHeight>>,
    version: Option<CollectionSnapshot>,
    changes: Option<(u64, Vec<Change>)>,
}

impl<T> Snapshot<T> {
    fn new() -> Self {
        Self {
            items: Rc::new(Vec::new()),
            keys: None,
            revision: None,
            height: None,
            version: None,
            changes: None,
        }
    }

    fn keys(&self) -> &RowKeys<T> {
        self.keys
            .as_ref()
            .expect("invariant: a collection validates its key factory before reading rows")
    }

    fn check_keys(&self) -> Result<(), CollectionError> {
        self.keys
            .as_ref()
            .map(|_| ())
            .ok_or(CollectionError::MissingKeyFactory)
    }

    fn row_revision(&self, index: usize) -> Option<u64> {
        self.revision.as_ref()?(self.items.get(index)?)
    }

    fn row_height(&self, index: usize) -> Option<RowHeight> {
        Some(self.height.as_ref()?(self.items.get(index)?))
    }

    fn changes_since(&self, revision: u64) -> Option<Vec<Change>> {
        self.changes
            .as_ref()
            .filter(|(since, _)| *since == revision)
            .map(|(_, changes)| changes.clone())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ColumnWidth {
    Fixed(Length),
    Flex(f32),
}

impl From<Length> for ColumnWidth {
    fn from(v: Length) -> Self {
        ColumnWidth::Fixed(v)
    }
}

#[must_use]
pub const fn fr(weight: f32) -> ColumnWidth {
    ColumnWidth::Flex(weight)
}

pub struct Column<T> {
    id: String,
    header: Box<dyn Fn() -> Element>,
    cell: Option<ElementFactory<T>>,
    width: ColumnWidth,
    min_width: Option<f32>,
    max_width: Option<f32>,
}

impl<T> Column<T> {
    #[must_use]
    pub fn id(&self) -> &str {
        &self.id
    }
}

pub struct ColumnBuilder<T> {
    id: String,
    header: Option<Box<dyn Fn() -> Element>>,
    cell: Option<ElementFactory<T>>,
    width: ColumnWidth,
    min_width: Option<f32>,
    max_width: Option<f32>,
}

impl<T> ColumnBuilder<T> {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            header: None,
            cell: None,
            width: ColumnWidth::Flex(1.0),
            min_width: None,
            max_width: None,
        }
    }

    pub fn header(mut self, header: impl Fn() -> Element + 'static) -> Self {
        self.header = Some(Box::new(header));
        self
    }

    pub fn cell(mut self, f: impl Fn(&T) -> Element + 'static) -> Self {
        self.cell = Some(Box::new(f));
        self
    }

    pub fn width(mut self, width: impl Into<ColumnWidth>) -> Self {
        self.width = width.into();
        self
    }

    pub fn min_width(mut self, min: impl NumberArg) -> Self {
        self.min_width = Some(min.into_f32());
        self
    }

    pub fn max_width(mut self, max: impl NumberArg) -> Self {
        self.max_width = Some(max.into_f32());
        self
    }

    #[track_caller]
    pub fn build(self) -> Column<T> {
        let origin = Origin::here();
        Column {
            id: self.id,
            header: self
                .header
                .unwrap_or_else(|| Box::new(move || Text::new("").build().declared_at(origin))),
            cell: self.cell,
            width: self.width,
            min_width: self.min_width,
            max_width: self.max_width,
        }
    }
}

fn check_unique_keys<T>(snapshot: &Snapshot<T>) -> Result<(), CollectionError> {
    snapshot.check_keys()?;
    let mut seen = HashSet::with_capacity(snapshot.items.len());
    let unique = snapshot
        .items
        .iter()
        .all(|item| seen.insert(snapshot.keys().row_key(item)));
    if unique {
        Ok(())
    } else {
        Err(CollectionError::DuplicateKey)
    }
}

fn check_row_height(height: Length) -> Result<f32, CollectionError> {
    match height {
        Length::Px(v) if v.is_finite() && v > 0.0 => Ok(v),
        _ => Err(CollectionError::InvalidSize(format!(
            "estimated row height {height:?}: expected finite positive px(..)"
        ))),
    }
}

fn height_f32(height: Length) -> f32 {
    match height {
        Length::Px(v) => v,
        _ => f32::NAN,
    }
}

fn check_column<T>(col: &Column<T>) -> Result<(), CollectionError> {
    if col.id.is_empty() {
        return Err(CollectionError::Validation(
            "table column id must not be empty".into(),
        ));
    }
    if col.cell.is_none() {
        return Err(CollectionError::Validation(format!(
            "column `{}` is missing .cell(..): a cell factory is required",
            col.id
        )));
    }
    let track_ok = match col.width {
        ColumnWidth::Fixed(Length::Px(v) | Length::Pct(v)) => v.is_finite() && v >= 0.0,
        ColumnWidth::Fixed(Length::Auto) => false,
        ColumnWidth::Flex(w) => w.is_finite() && w >= 0.0,
    };
    if !track_ok {
        return Err(CollectionError::InvalidTrack(format!(
            "column `{}` has an invalid track width: expected finite non-negative \
             px(..), pct(..), or fr(..) (Auto would require scanning virtual rows)",
            col.id
        )));
    }
    let bounds_ok = col.min_width.is_none_or(|m| m.is_finite() && m >= 0.0)
        && col.max_width.is_none_or(|m| m.is_finite() && m >= 0.0)
        && match (col.min_width, col.max_width) {
            (Some(min), Some(max)) => min <= max,
            _ => true,
        };
    if !bounds_ok {
        return Err(CollectionError::InvalidSize(format!(
            "column `{}` has invalid width bounds (min: {:?}, max: {:?}): \
             expected finite non-negative bounds with min <= max",
            col.id, col.min_width, col.max_width
        )));
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct RowChrome {
    pad_l: f32,
    pad_r: f32,
    mar_l: f32,
    mar_r: f32,
    gap: f32,
}

fn row_chrome(what: &'static str, styles: &[Style]) -> Result<RowChrome, CollectionError> {
    let resolved = Style::compose(styles).resolve_layout();
    let bad = |why: String| {
        CollectionError::Validation(format!(
            "table {what} styles break the column track: {why} (row containers \
             must be axis row, no wrap, justify start, in-flow, grid-free; \
             horizontal padding/margins/gap must match across header and body)"
        ))
    };
    if resolved.axis != Axis::Row {
        return Err(bad("axis must be row".into()));
    }
    if resolved.wrap {
        return Err(bad("wrap must be off".into()));
    }
    if resolved.justify != JustifyContent::START {
        return Err(bad("justify must be start".into()));
    }
    if !matches!(resolved.align_self, None | Some(AlignSelf::STRETCH)) {
        return Err(bad("align_self must be unset or stretch".into()));
    }
    if resolved.absolute.is_some() {
        return Err(bad("absolute positioning is unsupported on rows".into()));
    }
    if resolved.grid_columns.is_some() || resolved.grid_rows.is_some() {
        return Err(bad("grid tracks are unsupported on rows".into()));
    }
    let gap = resolved
        .column_gap
        .unwrap_or(resolved.gap)
        .fixed()
        .ok_or_else(|| bad("gap must be px".into()))?;
    let padding = resolved
        .padding
        .fixed()
        .ok_or_else(|| bad("padding must be px".into()))?;
    let margin = resolved
        .margin
        .fixed()
        .ok_or_else(|| bad("margins must be px".into()))?;
    for (name, v) in [
        ("gap", gap),
        ("padding.left", padding.left),
        ("padding.right", padding.right),
        ("padding.top", padding.top),
        ("padding.bottom", padding.bottom),
        ("margin.left", margin.left),
        ("margin.right", margin.right),
        ("margin.top", margin.top),
        ("margin.bottom", margin.bottom),
    ] {
        if !v.is_finite() {
            return Err(bad(format!("{name} must be finite")));
        }
    }
    if gap < 0.0 {
        return Err(bad("gap must be >= 0".into()));
    }
    if padding.left < 0.0 || padding.right < 0.0 || padding.top < 0.0 || padding.bottom < 0.0 {
        return Err(bad("padding must be >= 0".into()));
    }
    Ok(RowChrome {
        pad_l: padding.left,
        pad_r: padding.right,
        mar_l: margin.left,
        mar_r: margin.right,
        gap,
    })
}

fn check_row_chrome_match(header: &RowChrome, body: &RowChrome) -> Result<(), CollectionError> {
    let mismatch = |what: &str, h: f32, b: f32| {
        CollectionError::Validation(format!(
            "table header_styles and row_styles disagree on {what} ({h} vs {b}): \
             horizontal padding L/R, margins L/R, and column gap must match so \
             header and body columns share x positions (vertical \
             padding/margins may differ freely)"
        ))
    };
    if header.pad_l != body.pad_l {
        return Err(mismatch("left padding", header.pad_l, body.pad_l));
    }
    if header.pad_r != body.pad_r {
        return Err(mismatch("right padding", header.pad_r, body.pad_r));
    }
    if header.mar_l != body.mar_l {
        return Err(mismatch("left margin", header.mar_l, body.mar_l));
    }
    if header.mar_r != body.mar_r {
        return Err(mismatch("right margin", header.mar_r, body.mar_r));
    }
    if header.gap != body.gap {
        return Err(mismatch("column gap", header.gap, body.gap));
    }
    Ok(())
}

fn table_chrome(
    row_styles: &[Style],
    header_styles: &[Style],
) -> Result<(f32, f32, f32), CollectionError> {
    let chrome = if row_styles.is_empty() {
        row_chrome("header_styles", header_styles)?
    } else {
        row_chrome("row_styles", row_styles)?
    };
    Ok((chrome.pad_l, chrome.pad_r, chrome.gap))
}

fn validated_table_chrome(row_styles: &[Style], header_styles: &[Style]) -> (f32, f32, f32) {
    table_chrome(row_styles, header_styles)
        .expect("invariant: table row and header chrome is checked by validate before layout")
}

fn chrome_inset(pad_l: f32, pad_r: f32, gap: f32, cols: usize) -> f32 {
    pad_l + pad_r + gap * cols.saturating_sub(1) as f32
}

fn check_cell_styles(styles: &[Style]) -> Result<(), CollectionError> {
    let resolved = Style::compose(styles).resolve_layout();
    if resolved.margin.left != crate::style::Offset::ZERO
        || resolved.margin.right != crate::style::Offset::ZERO
    {
        return Err(CollectionError::Validation(
            "table cell_styles must not set left/right margin: margins sit \
             outside the fixed tracks and would shift column x positions; put \
             spacing as padding inside cells (border-box)"
                .into(),
        ));
    }
    if resolved.absolute.is_some() {
        return Err(CollectionError::Validation(
            "table cell_styles must not use absolute positioning: cells are \
             track-placed"
                .into(),
        ));
    }
    if resolved.width != crate::style::Extent::Length(Length::Auto)
        || resolved.min_width != Length::Auto
        || resolved.max_width != Length::Auto
        || resolved.flex_grow != 0.0
    {
        return Err(CollectionError::InvalidSize(
            "table cell_styles must not set width/min_width/max_width/flex_grow: \
             the shared column track (plus column min/max) is enforced on \
             every outer cell box"
                .into(),
        ));
    }
    Ok(())
}

fn validate_table_structure<T>(
    columns: &[Column<T>],
    header_styles: &[Style],
    row_styles: &[Style],
    cell_styles: &[Style],
) -> Result<(), CollectionError> {
    if columns.is_empty() {
        return Err(CollectionError::Validation(
            "table has no columns: at least one column is required".into(),
        ));
    }
    let mut seen = HashSet::new();
    for col in columns {
        if col.id.is_empty() {
            return Err(CollectionError::Validation(
                "table column id must not be empty".into(),
            ));
        }
        if !seen.insert(col.id.clone()) {
            return Err(CollectionError::DuplicateColumnId);
        }
    }
    for col in columns {
        check_column(col)?;
    }
    let header_chrome = row_chrome("header_styles", header_styles)?;
    let body_chrome = row_chrome("row_styles", row_styles)?;
    check_row_chrome_match(&header_chrome, &body_chrome)?;
    check_cell_styles(cell_styles)?;
    Ok(())
}

fn plan_widths(
    tracks: &[(ColumnWidth, Option<f32>, Option<f32>)],
    available_width: f32,
    inset: f32,
) -> Vec<f32> {
    let available = if available_width.is_finite() {
        available_width.max(0.0)
    } else {
        0.0
    };
    let inset = if inset.is_finite() && inset > 0.0 {
        inset
    } else {
        0.0
    };
    let available = (available - inset).max(0.0);
    let fixed_total: f32 = tracks
        .iter()
        .map(|(track, _, _)| match track {
            ColumnWidth::Fixed(Length::Px(v)) if v.is_finite() && *v >= 0.0 => *v,
            ColumnWidth::Fixed(Length::Pct(p)) if p.is_finite() && *p >= 0.0 => {
                available * p / 100.0
            }
            _ => 0.0,
        })
        .sum();
    let flex_total: f32 = tracks
        .iter()
        .map(|(track, _, _)| match track {
            ColumnWidth::Flex(w) if w.is_finite() && *w >= 0.0 => *w,
            _ => 0.0,
        })
        .sum();
    let remaining = (available - fixed_total).max(0.0);
    tracks
        .iter()
        .map(|(track, min, max)| {
            let base = match track {
                ColumnWidth::Fixed(Length::Px(v)) if v.is_finite() && *v >= 0.0 => *v,
                ColumnWidth::Fixed(Length::Pct(p)) if p.is_finite() && *p >= 0.0 => {
                    available * p / 100.0
                }
                ColumnWidth::Fixed(_) => 0.0,
                ColumnWidth::Flex(w) if w.is_finite() && *w >= 0.0 && flex_total > 0.0 => {
                    remaining * *w / flex_total
                }
                ColumnWidth::Flex(_) => 0.0,
            };
            let lo = min.unwrap_or(0.0);
            let hi = max.unwrap_or(f32::INFINITY);
            base.clamp(lo.max(0.0), hi.max(lo.max(0.0)))
        })
        .collect()
}

fn outer_cell(
    width: f32,
    min: Option<f32>,
    max: Option<f32>,
    cell_styles: &[Style],
) -> element::Container {
    let mut cell = element::Container::new();
    for s in cell_styles {
        cell = cell.style(s.clone());
    }
    cell = cell.width(Length::Px(width));
    cell = cell.style(Style::new().flex_shrink(0.0));
    if let Some(min) = min {
        cell = cell.style(Style::new().min_width(Length::Px(min)));
    }
    if let Some(max) = max {
        cell = cell.style(Style::new().max_width(Length::Px(max)));
    }
    cell
}

pub struct List<T> {
    origin: Origin,
    snapshot: Snapshot<T>,
    row_fn: Option<ElementFactory<T>>,
    prepared_row_fn: Option<PreparedFactory<T>>,
    batched_row_fn: Option<BatchedFactory<T>>,
    width_batched_row_fn: Option<WidthBatchedFactory<T>>,
    leased_row_fn: Option<LeasedFactory<T>>,
    width_class_fn: Option<WidthClass>,
    styles: Vec<Style>,
    virtualized: bool,
    estimated_row_height: Length,
    overscan: usize,
    overscan_pixels: Option<f32>,
    on_viewport: Option<Rc<dyn Fn(CollectionViewport)>>,
    initial_height: Option<Rc<dyn Fn(usize) -> f32>>,
    measured_uniform_rows: bool,
    width_probe: Option<usize>,
    shape_epoch: Option<u64>,
}

impl<T> List<T> {
    #[track_caller]
    pub fn new() -> Self {
        Self {
            origin: Origin::here(),
            snapshot: Snapshot::new(),
            row_fn: None,
            prepared_row_fn: None,
            batched_row_fn: None,
            width_batched_row_fn: None,
            leased_row_fn: None,
            width_class_fn: None,
            styles: Vec::new(),
            virtualized: false,
            estimated_row_height: Length::Px(32.0),
            overscan: 4,
            overscan_pixels: None,
            on_viewport: None,
            initial_height: None,
            measured_uniform_rows: false,
            width_probe: None,
            shape_epoch: None,
        }
    }

    pub fn items(mut self, items: impl IntoIterator<Item = T>) -> Self {
        self.snapshot.items = Rc::new(items.into_iter().collect());
        self
    }

    pub fn shared_items(mut self, items: Rc<Vec<T>>) -> Self {
        self.snapshot.items = items;
        self
    }

    pub fn key<K>(mut self, f: impl Fn(&T) -> K + 'static) -> Self
    where
        K: Into<Key>,
    {
        self.snapshot.keys = Some(RowKeys::Adapted(Box::new(move |v| f(v).into())));
        self
    }

    pub fn row_key(mut self, f: impl Fn(&T) -> u64 + 'static) -> Self {
        self.snapshot.keys = Some(RowKeys::Typed(Box::new(f)));
        self
    }

    pub fn revision(mut self, f: impl Fn(&T) -> Option<u64> + 'static) -> Self {
        self.snapshot.revision = Some(Box::new(f));
        self
    }

    pub fn row_height(mut self, f: impl Fn(&T) -> RowHeight + 'static) -> Self {
        self.snapshot.height = Some(Box::new(f));
        self
    }

    pub fn snapshot(mut self, snapshot: CollectionSnapshot) -> Self {
        self.snapshot.version = Some(snapshot);
        self
    }

    pub fn changed_since(mut self, revision: u64, changes: Vec<Change>) -> Self {
        self.snapshot.changes = Some((revision, changes));
        self
    }

    pub fn row(mut self, f: impl Fn(&T) -> Element + 'static) -> Self {
        self.row_fn = Some(Box::new(f));
        self
    }

    pub fn try_row(
        mut self,
        f: impl Fn(&T) -> Result<crate::collection_runtime::PreparedCollectionRow, CollectionError>
            + 'static,
    ) -> Self {
        self.prepared_row_fn = Some(Box::new(f));
        self.batched_row_fn = None;
        self.width_batched_row_fn = None;
        self.leased_row_fn = None;
        self
    }

    pub fn try_batched_row(
        mut self,
        f: impl Fn(&T) -> Result<BatchedCollectionRow, CollectionError> + 'static,
    ) -> Self {
        self.batched_row_fn = Some(Box::new(f));
        self.prepared_row_fn = None;
        self.width_batched_row_fn = None;
        self.leased_row_fn = None;
        self
    }

    pub fn width_class(mut self, f: impl Fn(f32) -> f32 + 'static) -> Self {
        self.width_class_fn = Some(Box::new(f));
        self
    }

    pub fn try_batched_row_with_layout(
        mut self,
        f: impl Fn(&T, &CollectionLayout) -> Result<BatchedCollectionRow, CollectionError> + 'static,
    ) -> Self {
        self.width_batched_row_fn = Some(Box::new(f));
        self.prepared_row_fn = None;
        self.batched_row_fn = None;
        self.leased_row_fn = None;
        self
    }

    pub fn try_leased_row(
        mut self,
        f: impl Fn(&T, &CollectionLayout) -> Result<CollectionRow, CollectionError> + 'static,
    ) -> Self {
        self.leased_row_fn = Some(Box::new(f));
        self.prepared_row_fn = None;
        self.batched_row_fn = None;
        self.width_batched_row_fn = None;
        self
    }

    pub fn style(mut self, style: Style) -> Self {
        self.styles.push(style);
        self
    }

    pub fn styles(mut self, styles: impl AsRef<[Style]>) -> Self {
        self.styles.extend(styles.as_ref().iter().cloned());
        self
    }

    pub fn virtualize(mut self) -> Self {
        self.virtualized = true;
        self
    }

    pub fn estimated_row_height(mut self, height: Length) -> Self {
        self.estimated_row_height = height;
        self
    }

    pub fn overscan(mut self, overscan: usize) -> Self {
        self.overscan = overscan;
        self
    }

    pub fn overscan_pixels(mut self, pixels: f32) -> Self {
        self.overscan_pixels = Some(pixels);
        self
    }

    pub fn on_viewport(mut self, callback: impl Fn(CollectionViewport) + 'static) -> Self {
        self.on_viewport = Some(Rc::new(callback));
        self
    }

    pub fn measured_uniform_rows(mut self) -> Self {
        self.measured_uniform_rows = true;
        self
    }

    pub fn width_probe(mut self, index: usize) -> Self {
        self.width_probe = Some(index);
        self
    }

    pub fn shape_epoch(mut self, epoch: u64) -> Self {
        self.shape_epoch = Some(epoch);
        self
    }

    pub fn initial_height(mut self, height: impl Fn(usize) -> f32 + 'static) -> Self {
        self.initial_height = Some(Rc::new(height));
        self
    }

    #[must_use]
    pub fn is_virtualized(&self) -> bool {
        self.virtualized
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.snapshot.items.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.snapshot.items.is_empty()
    }

    pub fn validate(&self) -> Result<(), CollectionError> {
        check_unique_keys(&self.snapshot)?;
        if self.row_fn.is_none()
            && self.prepared_row_fn.is_none()
            && self.batched_row_fn.is_none()
            && self.width_batched_row_fn.is_none()
            && self.leased_row_fn.is_none()
        {
            return Err(CollectionError::MissingRowFactory);
        }
        check_row_height(self.estimated_row_height)?;
        Ok(())
    }

    pub fn build(self) -> Element
    where
        T: 'static,
    {
        Element::collection(self.descriptor())
    }

    pub fn descriptor(self) -> CollectionDescriptor
    where
        T: 'static,
    {
        let source: Rc<dyn CollectionSource> = Rc::new(ListSource {
            origin: self.origin,
            snapshot: self.snapshot,
            row_fn: self.row_fn,
            prepared_row_fn: self.prepared_row_fn,
            batched_row_fn: self.batched_row_fn,
            width_batched_row_fn: self.width_batched_row_fn,
            leased_row_fn: self.leased_row_fn,
            width_class_fn: self.width_class_fn,
            estimated_row_height: self.estimated_row_height,
        });
        let mut descriptor = CollectionDescriptor::new(
            source,
            self.styles,
            self.virtualized,
            height_f32(self.estimated_row_height),
            self.overscan,
        );
        descriptor.origin = self.origin;
        descriptor.overscan_pixels = self.overscan_pixels;
        descriptor.on_viewport = self.on_viewport;
        descriptor.initial_height = self.initial_height;
        descriptor.measured_uniform_rows = self.measured_uniform_rows;
        descriptor.width_probe = self.width_probe;
        descriptor.shape_epoch = self.shape_epoch;
        descriptor
    }
}

impl<T> Default for List<T> {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

pub struct ListSource<T> {
    origin: Origin,
    snapshot: Snapshot<T>,
    row_fn: Option<ElementFactory<T>>,
    prepared_row_fn: Option<PreparedFactory<T>>,
    batched_row_fn: Option<BatchedFactory<T>>,
    width_batched_row_fn: Option<WidthBatchedFactory<T>>,
    leased_row_fn: Option<LeasedFactory<T>>,
    width_class_fn: Option<WidthClass>,
    estimated_row_height: Length,
}

fn list_item(row: Element) -> Element {
    let origin = row.origin;
    element::Container::new()
        .child(row)
        .build()
        .declared_at(origin)
        .role(Role::ListItem)
}

impl<T> CollectionSource for ListSource<T> {
    fn len(&self) -> usize {
        self.snapshot.items.len()
    }

    fn width_sensitive(&self) -> bool {
        self.width_batched_row_fn.is_some() || self.leased_row_fn.is_some()
    }

    fn width_class(&self, width: f32) -> u32 {
        self.width_class_fn
            .as_ref()
            .map_or(width, |class| class(width))
            .to_bits()
    }

    fn key(&self, index: usize) -> Key {
        self.snapshot.keys().key(&self.snapshot.items[index])
    }

    fn row_key(&self, index: usize) -> u64 {
        self.snapshot.keys().row_key(&self.snapshot.items[index])
    }

    fn row_revision(&self, index: usize) -> Option<u64> {
        self.snapshot.row_revision(index)
    }

    fn row_height(&self, index: usize) -> Option<RowHeight> {
        self.snapshot.row_height(index)
    }

    fn snapshot(&self) -> Option<CollectionSnapshot> {
        self.snapshot.version
    }

    fn changes_since(&self, revision: u64) -> Option<Vec<Change>> {
        self.snapshot.changes_since(revision)
    }

    fn layout(&self, available_width: f32) -> CollectionLayout {
        let content_width = if available_width.is_finite() {
            available_width.max(0.0)
        } else {
            0.0
        };
        CollectionLayout {
            content_width,
            column_widths: Vec::new(),
        }
    }

    fn row(&self, index: usize, _layout: &CollectionLayout) -> Element {
        let body = match (&self.row_fn, self.snapshot.items.get(index)) {
            (Some(f), Some(item)) => f(item),
            _ => Text::new("[aqua] List::row(..) missing")
                .build()
                .declared_at(self.origin),
        };
        list_item(body)
    }

    fn prepare_row(
        &self,
        index: usize,
        layout: &CollectionLayout,
    ) -> Result<crate::collection_runtime::PreparedCollectionRow, CollectionError> {
        if let Some(factory) = &self.prepared_row_fn {
            let mut row = factory(&self.snapshot.items[index])?;
            row.element = list_item(row.element);
            Ok(row)
        } else {
            Ok(crate::collection_runtime::PreparedCollectionRow {
                element: self.row(index, layout),
                selection_sources: Vec::new(),
            })
        }
    }

    fn probe_row(
        &self,
        index: usize,
        layout: &CollectionLayout,
    ) -> Result<Element, CollectionError> {
        if self.row_fn.is_none() {
            return Err(CollectionError::Validation(
                "a fallible list with a width probe requires an inert row factory".into(),
            ));
        }
        Ok(self.row(index, layout))
    }

    fn prepare_row_with_batches(
        &self,
        index: usize,
        layout: &CollectionLayout,
    ) -> Result<crate::collection_runtime::CollectionPreparedWithBatches, CollectionError> {
        if let Some(factory) = &self.width_batched_row_fn {
            let row = factory(&self.snapshot.items[index], layout)?;
            return Ok((
                PreparedCollectionRow {
                    element: list_item(row.element),
                    selection_sources: Vec::new(),
                },
                row.batches,
            ));
        }
        if let Some(factory) = &self.batched_row_fn {
            let row = factory(&self.snapshot.items[index])?;
            Ok((
                PreparedCollectionRow {
                    element: list_item(row.element),
                    selection_sources: Vec::new(),
                },
                row.batches,
            ))
        } else {
            Ok((self.prepare_row(index, layout)?, Vec::new()))
        }
    }

    fn mount_row(
        &self,
        index: usize,
        layout: &CollectionLayout,
    ) -> Result<CollectionRow, CollectionError> {
        if let Some(factory) = &self.leased_row_fn {
            let row = factory(&self.snapshot.items[index], layout)?;
            return Ok(CollectionRow {
                element: list_item(row.element),
                ..row
            });
        }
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

    fn header(&self, _layout: &CollectionLayout) -> Option<Element> {
        None
    }

    fn role(&self) -> CollectionRole {
        CollectionRole::List
    }

    fn validate(&self) -> Result<(), CollectionError> {
        self.snapshot.check_keys()?;
        if self.row_fn.is_none()
            && self.prepared_row_fn.is_none()
            && self.batched_row_fn.is_none()
            && self.width_batched_row_fn.is_none()
            && self.leased_row_fn.is_none()
        {
            return Err(CollectionError::MissingRowFactory);
        }
        check_row_height(self.estimated_row_height)?;
        Ok(())
    }
}

pub struct Table<T> {
    origin: Origin,
    snapshot: Snapshot<T>,
    columns: Vec<Column<T>>,
    styles: Vec<Style>,
    header_styles: Vec<Style>,
    row_styles: Vec<Style>,
    cell_styles: Vec<Style>,
    virtualized: bool,
    estimated_row_height: Length,
    overscan: usize,
    overscan_pixels: Option<f32>,
    on_viewport: Option<Rc<dyn Fn(CollectionViewport)>>,
    initial_height: Option<Rc<dyn Fn(usize) -> f32>>,
    measured_uniform_rows: bool,
}

impl<T> Table<T> {
    #[track_caller]
    pub fn new() -> Self {
        Self {
            origin: Origin::here(),
            snapshot: Snapshot::new(),
            columns: Vec::new(),
            styles: Vec::new(),
            header_styles: Vec::new(),
            row_styles: Vec::new(),
            cell_styles: Vec::new(),
            virtualized: false,
            estimated_row_height: Length::Px(32.0),
            overscan: 4,
            overscan_pixels: None,
            on_viewport: None,
            initial_height: None,
            measured_uniform_rows: false,
        }
    }

    pub fn items(mut self, items: impl IntoIterator<Item = T>) -> Self {
        self.snapshot.items = Rc::new(items.into_iter().collect());
        self
    }

    pub fn shared_items(mut self, items: Rc<Vec<T>>) -> Self {
        self.snapshot.items = items;
        self
    }

    pub fn key<K>(mut self, f: impl Fn(&T) -> K + 'static) -> Self
    where
        K: Into<Key>,
    {
        self.snapshot.keys = Some(RowKeys::Adapted(Box::new(move |v| f(v).into())));
        self
    }

    pub fn row_key(mut self, f: impl Fn(&T) -> u64 + 'static) -> Self {
        self.snapshot.keys = Some(RowKeys::Typed(Box::new(f)));
        self
    }

    pub fn revision(mut self, f: impl Fn(&T) -> Option<u64> + 'static) -> Self {
        self.snapshot.revision = Some(Box::new(f));
        self
    }

    pub fn row_height(mut self, f: impl Fn(&T) -> RowHeight + 'static) -> Self {
        self.snapshot.height = Some(Box::new(f));
        self
    }

    pub fn snapshot(mut self, snapshot: CollectionSnapshot) -> Self {
        self.snapshot.version = Some(snapshot);
        self
    }

    pub fn changed_since(mut self, revision: u64, changes: Vec<Change>) -> Self {
        self.snapshot.changes = Some((revision, changes));
        self
    }

    pub fn columns(mut self, columns: impl IntoIterator<Item = Column<T>>) -> Self {
        self.columns = columns.into_iter().collect();
        self
    }

    pub fn style(mut self, style: Style) -> Self {
        self.styles.push(style);
        self
    }

    pub fn styles(mut self, styles: impl AsRef<[Style]>) -> Self {
        self.styles.extend(styles.as_ref().iter().cloned());
        self
    }

    pub fn header_styles(mut self, styles: impl AsRef<[Style]>) -> Self {
        self.header_styles.extend(styles.as_ref().iter().cloned());
        self
    }

    pub fn row_styles(mut self, styles: impl AsRef<[Style]>) -> Self {
        self.row_styles.extend(styles.as_ref().iter().cloned());
        self
    }

    pub fn cell_styles(mut self, styles: impl AsRef<[Style]>) -> Self {
        self.cell_styles.extend(styles.as_ref().iter().cloned());
        self
    }

    pub fn virtualize(mut self) -> Self {
        self.virtualized = true;
        self
    }

    pub fn estimated_row_height(mut self, height: Length) -> Self {
        self.estimated_row_height = height;
        self
    }

    pub fn overscan(mut self, overscan: usize) -> Self {
        self.overscan = overscan;
        self
    }

    pub fn overscan_pixels(mut self, pixels: f32) -> Self {
        self.overscan_pixels = Some(pixels);
        self
    }

    pub fn on_viewport(mut self, callback: impl Fn(CollectionViewport) + 'static) -> Self {
        self.on_viewport = Some(Rc::new(callback));
        self
    }

    pub fn measured_uniform_rows(mut self) -> Self {
        self.measured_uniform_rows = true;
        self
    }

    pub fn initial_height(mut self, height: impl Fn(usize) -> f32 + 'static) -> Self {
        self.initial_height = Some(Rc::new(height));
        self
    }

    #[must_use]
    pub fn is_virtualized(&self) -> bool {
        self.virtualized
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.snapshot.items.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.snapshot.items.is_empty()
    }

    #[must_use]
    pub fn column_len(&self) -> usize {
        self.columns.len()
    }

    pub fn column_widths(&self, available_width: f32) -> Result<Vec<f32>, CollectionError> {
        let (pad_l, pad_r, gap) = table_chrome(&self.row_styles, &self.header_styles)?;
        let inset = chrome_inset(pad_l, pad_r, gap, self.columns.len());
        Ok(plan_widths(&self.track_specs(), available_width, inset))
    }

    pub fn validate(&self) -> Result<(), CollectionError> {
        validate_table_structure(
            &self.columns,
            &self.header_styles,
            &self.row_styles,
            &self.cell_styles,
        )?;
        check_unique_keys(&self.snapshot)?;
        check_row_height(self.estimated_row_height)?;
        Ok(())
    }

    pub fn build(self) -> Element
    where
        T: 'static,
    {
        Element::collection(self.descriptor())
    }

    pub fn descriptor(self) -> CollectionDescriptor
    where
        T: 'static,
    {
        let source: Rc<dyn CollectionSource> = Rc::new(TableSource {
            origin: self.origin,
            snapshot: self.snapshot,
            columns: self.columns,
            header_styles: self.header_styles,
            row_styles: self.row_styles,
            cell_styles: self.cell_styles,
            estimated_row_height: self.estimated_row_height,
            plan_cache: RefCell::new(None),
        });
        let mut descriptor = CollectionDescriptor::new(
            source,
            self.styles,
            self.virtualized,
            height_f32(self.estimated_row_height),
            self.overscan,
        );
        descriptor.origin = self.origin;
        descriptor.overscan_pixels = self.overscan_pixels;
        descriptor.on_viewport = self.on_viewport;
        descriptor.initial_height = self.initial_height;
        descriptor.measured_uniform_rows = self.measured_uniform_rows;
        descriptor
    }

    fn track_specs(&self) -> Vec<(ColumnWidth, Option<f32>, Option<f32>)> {
        self.columns
            .iter()
            .map(|c| (c.width, c.min_width, c.max_width))
            .collect()
    }
}

impl<T> Default for Table<T> {
    #[track_caller]
    fn default() -> Self {
        Self::new()
    }
}

pub struct TableSource<T> {
    origin: Origin,
    snapshot: Snapshot<T>,
    columns: Vec<Column<T>>,
    header_styles: Vec<Style>,
    row_styles: Vec<Style>,
    cell_styles: Vec<Style>,
    estimated_row_height: Length,
    plan_cache: RefCell<Option<(u32, Vec<f32>)>>,
}

impl<T> TableSource<T> {
    fn track_specs(&self) -> Vec<(ColumnWidth, Option<f32>, Option<f32>)> {
        self.columns
            .iter()
            .map(|c| (c.width, c.min_width, c.max_width))
            .collect()
    }

    fn plan(&self, available_width: f32) -> Vec<f32> {
        let available = if available_width.is_finite() {
            available_width.max(0.0)
        } else {
            0.0
        };
        let bits = available.to_bits();
        if let Some((cached, widths)) = self.plan_cache.borrow().as_ref()
            && *cached == bits
        {
            return widths.clone();
        }
        let (pad_l, pad_r, gap) = validated_table_chrome(&self.row_styles, &self.header_styles);
        let inset = chrome_inset(pad_l, pad_r, gap, self.columns.len());
        let widths = plan_widths(&self.track_specs(), available, inset);
        *self.plan_cache.borrow_mut() = Some((bits, widths.clone()));
        widths
    }

    fn inset(&self) -> f32 {
        let (pad_l, pad_r, gap) = validated_table_chrome(&self.row_styles, &self.header_styles);
        chrome_inset(pad_l, pad_r, gap, self.columns.len())
    }

    fn cell_box(&self, col_index: usize, width: f32, inner: Element) -> Element {
        let col = &self.columns[col_index];
        let mut cell = outer_cell(width, col.min_width, col.max_width, &self.cell_styles);
        if self.cell_styles.is_empty()
            && self.header_styles.is_empty()
            && self.row_styles.is_empty()
        {
            cell = cell.padding(8).align(crate::style::Align::Center);
        }
        let origin = inner.origin;
        cell.child(inner).build().declared_at(origin)
    }
}

impl<T> CollectionSource for TableSource<T> {
    fn len(&self) -> usize {
        self.snapshot.items.len()
    }

    fn key(&self, index: usize) -> Key {
        self.snapshot.keys().key(&self.snapshot.items[index])
    }

    fn row_key(&self, index: usize) -> u64 {
        self.snapshot.keys().row_key(&self.snapshot.items[index])
    }

    fn row_revision(&self, index: usize) -> Option<u64> {
        self.snapshot.row_revision(index)
    }

    fn row_height(&self, index: usize) -> Option<RowHeight> {
        self.snapshot.row_height(index)
    }

    fn snapshot(&self) -> Option<CollectionSnapshot> {
        self.snapshot.version
    }

    fn changes_since(&self, revision: u64) -> Option<Vec<Change>> {
        self.snapshot.changes_since(revision)
    }

    fn layout(&self, available_width: f32) -> CollectionLayout {
        let column_widths = self.plan(available_width);
        CollectionLayout {
            content_width: column_widths.iter().sum::<f32>() + self.inset(),
            column_widths,
        }
    }

    fn row(&self, index: usize, layout: &CollectionLayout) -> Element {
        let mut row = element::Container::new();
        for s in &self.row_styles {
            row = row.style(s.clone());
        }
        for (i, col) in self.columns.iter().enumerate() {
            let width = layout.column_widths.get(i).copied().unwrap_or(0.0);
            let inner = match (&col.cell, self.snapshot.items.get(index)) {
                (Some(f), Some(item)) => f(item),
                _ => Text::new("[aqua] Column::cell(..) missing")
                    .build()
                    .declared_at(self.origin),
            };
            let cell = self.cell_box(i, width, inner).role(Role::Cell);
            row = row.child(cell);
        }
        row.build()
            .declared_at(self.origin)
            .part(crate::theme::Part::Row)
            .role(Role::Row)
    }

    fn header(&self, layout: &CollectionLayout) -> Option<Element> {
        let mut bar = element::Container::new();
        for s in &self.header_styles {
            bar = bar.style(s.clone());
        }
        for (i, col) in self.columns.iter().enumerate() {
            let width = layout.column_widths.get(i).copied().unwrap_or(0.0);
            let cell = self
                .cell_box(i, width, (col.header)())
                .role(Role::ColumnHeader);
            bar = bar.child(cell);
        }
        Some(
            bar.build()
                .declared_at(self.origin)
                .part(crate::theme::Part::Header)
                .role(Role::Row),
        )
    }

    fn role(&self) -> CollectionRole {
        CollectionRole::Table
    }

    fn validate(&self) -> Result<(), CollectionError> {
        validate_table_structure(
            &self.columns,
            &self.header_styles,
            &self.row_styles,
            &self.cell_styles,
        )?;
        self.snapshot.check_keys()?;
        check_row_height(self.estimated_row_height)?;
        Ok(())
    }
}

impl<T: 'static> From<List<T>> for Element {
    fn from(list: List<T>) -> Self {
        list.build()
    }
}

impl<T: 'static> From<Table<T>> for Element {
    fn from(table: Table<T>) -> Self {
        table.build()
    }
}

pub use aqua_layout::height_index::{HeightIndex, RowRange, RowSlot};

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::collection_runtime::CollectionError;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RowHeight {
    Estimated(f32),
    Remembered(f32),
    Measured(f32),
}

impl RowHeight {
    #[must_use]
    pub fn px(self) -> f32 {
        match self {
            Self::Estimated(px) | Self::Remembered(px) | Self::Measured(px) => px,
        }
    }

    fn certainty(self) -> u8 {
        match self {
            Self::Estimated(_) => 0,
            Self::Remembered(_) => 1,
            Self::Measured(_) => 2,
        }
    }

    fn supersedes(self, ours: Self, revised: bool) -> bool {
        self.certainty() > ours.certainty()
            || (self.certainty() == ours.certainty()
                && match ours {
                    Self::Estimated(_) => true,
                    Self::Remembered(_) => revised,
                    Self::Measured(_) => false,
                })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Splice {
        at: usize,
        removed: usize,
        inserted: usize,
    },
    Update {
        rows: Range<usize>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Piece {
    Kept {
        from: usize,
        len: usize,
        updated: bool,
    },
    Added {
        len: usize,
    },
}

impl Piece {
    fn len(&self) -> usize {
        match self {
            Self::Kept { len, .. } | Self::Added { len } => *len,
        }
    }

    fn split(&self, at: usize) -> (Self, Self) {
        match *self {
            Self::Kept { from, len, updated } => (
                Self::Kept {
                    from,
                    len: at,
                    updated,
                },
                Self::Kept {
                    from: from + at,
                    len: len - at,
                    updated,
                },
            ),
            Self::Added { len } => (Self::Added { len: at }, Self::Added { len: len - at }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Edit {
    pieces: Vec<Piece>,
    len: usize,
}

impl Edit {
    pub(crate) fn unchanged(len: usize) -> Self {
        Self {
            pieces: vec![Piece::Kept {
                from: 0,
                len,
                updated: false,
            }],
            len,
        }
    }

    fn replaced(old: usize, before: usize, added: usize, after: usize) -> Self {
        Self {
            pieces: vec![
                Piece::Kept {
                    from: 0,
                    len: before,
                    updated: false,
                },
                Piece::Added { len: added },
                Piece::Kept {
                    from: old - after,
                    len: after,
                    updated: false,
                },
            ],
            len: before + added + after,
        }
    }

    pub(crate) fn from_changes(len: usize, changes: &[Change]) -> Result<Self, CollectionError> {
        let mut edit = Self::unchanged(len);
        for change in changes {
            edit.apply(change)?;
        }
        Ok(edit)
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }

    fn apply(&mut self, change: &Change) -> Result<(), CollectionError> {
        let within = |start: usize, end: usize| {
            if start <= end && end <= self.len {
                Ok(())
            } else {
                Err(CollectionError::ChangeOutOfBounds {
                    start,
                    end,
                    len: self.len,
                })
            }
        };
        match change {
            Change::Splice {
                at,
                removed,
                inserted,
            } => {
                let end = at.saturating_add(*removed);
                within(*at, end)?;
                let first = self.cut(*at);
                let last = self.cut(end);
                self.pieces
                    .splice(first..last, [Piece::Added { len: *inserted }]);
                self.len = self.len - removed + inserted;
            }
            Change::Update { rows } => {
                within(rows.start, rows.end)?;
                let first = self.cut(rows.start);
                let last = self.cut(rows.end);
                for piece in &mut self.pieces[first..last] {
                    if let Piece::Kept { updated, .. } = piece {
                        *updated = true;
                    }
                }
            }
        }
        Ok(())
    }

    fn cut(&mut self, at: usize) -> usize {
        let mut start = 0;
        for index in 0..self.pieces.len() {
            if at == start {
                return index;
            }
            let len = self.pieces[index].len();
            if at < start + len {
                let (before, after) = self.pieces[index].split(at - start);
                self.pieces.splice(index..=index, [before, after]);
                return index + 1;
            }
            start += len;
        }
        self.pieces.len()
    }

    fn placed(&self) -> impl Iterator<Item = (usize, &Piece)> {
        self.pieces.iter().scan(0, |start, piece| {
            let at = *start;
            *start += piece.len();
            Some((at, piece))
        })
    }

    pub(crate) fn first_added(&self) -> Option<usize> {
        self.placed()
            .find_map(|(at, piece)| matches!(piece, Piece::Added { .. }).then_some(at))
    }

    fn removed(&self, old: usize) -> Vec<Range<usize>> {
        let mut removed = Vec::new();
        let mut end = 0;
        for piece in &self.pieces {
            if let Piece::Kept { from, len, .. } = piece {
                if *from > end {
                    removed.push(end..*from);
                }
                end = from + len;
            }
        }
        if old > end {
            removed.push(end..old);
        }
        removed
    }

    pub(crate) fn reshapes(&self, old: usize) -> bool {
        self.len != old
            || self
                .pieces
                .iter()
                .any(|piece| matches!(piece, Piece::Added { len } if *len > 0))
    }

    pub(crate) fn moved(&self, range: RowRange) -> RowRange {
        let mut moved: Option<RowRange> = None;
        for (at, piece) in self.placed() {
            let Piece::Kept { from, len, .. } = piece else {
                continue;
            };
            let start = range.start.max(*from);
            let end = range.end.min(from + len);
            if start < end {
                let (start, end) = (at + start - from, at + end - from);
                moved = Some(RowRange {
                    start: moved.map_or(start, |range| range.start),
                    end,
                });
            }
        }
        moved.unwrap_or(RowRange::empty(0))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Row {
    id: u64,
    height: RowHeight,
    width: u32,
    margins: (f32, f32),
    shown: f32,
}

impl Row {
    fn new(id: u64, height: RowHeight, width: u32) -> Self {
        Self {
            id,
            height,
            width,
            margins: (0.0, 0.0),
            shown: 1.0,
        }
    }

    fn known_at(&self, width: u32) -> RowHeight {
        match self.height {
            RowHeight::Measured(px) if self.width != width => RowHeight::Remembered(px),
            height => height,
        }
    }

    fn told(self, hint: RowHint, width: u32, revised: bool) -> Self {
        let outdated = |height| match height {
            RowHeight::Measured(px) if revised => RowHeight::Remembered(px),
            height => height,
        };
        let ours = outdated(self.known_at(width));
        match hint {
            RowHint::Supplied(height) if height.supersedes(ours, revised) => Self {
                height,
                width,
                margins: (0.0, 0.0),
                ..self
            },
            RowHint::Supplied(_) | RowHint::Fallback(_) => Self {
                height: outdated(self.height),
                ..self
            },
        }
    }
}

enum Identity {
    Keyed(HashMap<u64, RowSlot>),
    Indexed(usize),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Sizing {
    Each,
    Uniform(f32),
}

pub(crate) struct RowTable {
    identity: Identity,
    rows: HeightIndex<Row>,
    baseline: f32,
    sizing: Sizing,
    gap: f32,
    width: u32,
    scaled: HashSet<RowSlot>,
    compared: usize,
}

impl RowTable {
    pub(crate) fn keyed(gap: f32, sizing: Sizing) -> Self {
        Self::new(Identity::Keyed(HashMap::new()), 0.0, gap, sizing)
    }

    pub(crate) fn indexed(len: usize, estimate: f32, gap: f32, sizing: Sizing) -> Self {
        Self::new(Identity::Indexed(len), estimate, gap, sizing)
    }

    fn new(identity: Identity, baseline: f32, gap: f32, sizing: Sizing) -> Self {
        Self {
            identity,
            rows: HeightIndex::default(),
            baseline,
            sizing,
            gap,
            width: 0,
            scaled: HashSet::new(),
            compared: 0,
        }
    }

    pub(crate) fn len(&self) -> usize {
        match &self.identity {
            Identity::Keyed(_) => self.rows.len(),
            Identity::Indexed(len) => *len,
        }
    }

    pub(crate) fn is_indexed(&self) -> bool {
        matches!(self.identity, Identity::Indexed(_))
    }

    pub(crate) fn compared(&self) -> usize {
        self.compared
    }

    pub(crate) fn writes(&self) -> u64 {
        self.rows.writes()
    }

    pub(crate) fn gap(&self) -> f32 {
        self.gap
    }

    pub(crate) fn key_at(&self, index: usize) -> Option<u64> {
        match &self.identity {
            Identity::Keyed(_) => self.rows.slot_at(index).map(|slot| self.rows.get(slot).id),
            Identity::Indexed(_) => None,
        }
    }

    pub(crate) fn index_of(&self, key: u64) -> Option<usize> {
        match &self.identity {
            Identity::Keyed(slots) => slots.get(&key).map(|slot| self.rows.index_of(*slot)),
            Identity::Indexed(_) => None,
        }
    }

    fn step(&self) -> f64 {
        let row = match self.sizing {
            Sizing::Each => self.baseline,
            Sizing::Uniform(height) => height,
        };
        f64::from(row) + f64::from(self.gap)
    }

    fn position(&self, index: usize) -> usize {
        match &self.identity {
            Identity::Keyed(_) => index,
            Identity::Indexed(_) => self.rows.partition_point(|row| row.id < index as u64),
        }
    }

    fn slot(&self, index: usize) -> Option<RowSlot> {
        let slot = self.rows.slot_at(self.position(index))?;
        let listed = match &self.identity {
            Identity::Keyed(_) => true,
            Identity::Indexed(_) => self.rows.get(slot).id == index as u64,
        };
        listed.then_some(slot)
    }

    fn row(&self, index: usize) -> Row {
        self.slot(index).map_or_else(
            || {
                Row::new(
                    index as u64,
                    RowHeight::Estimated(self.baseline),
                    self.width,
                )
            },
            |slot| *self.rows.get(slot),
        )
    }

    fn natural(&self, row: &Row) -> f64 {
        match self.sizing {
            Sizing::Each => {
                f64::from(row.height.px()) + f64::from(row.margins.0) + f64::from(row.margins.1)
            }
            Sizing::Uniform(height) => f64::from(height),
        }
    }

    fn extent(&self, row: &Row) -> f64 {
        let natural = self.natural(row);
        if row.shown == 1.0 {
            natural + f64::from(self.gap) - self.step()
        } else {
            (natural + f64::from(self.gap)) * f64::from(row.shown) - self.step()
        }
    }

    fn write(&mut self, index: usize, row: Row) -> bool {
        let extent = self.extent(&row);
        let slot = self.slot(index);
        let plain = extent == 0.0 && row.shown == 1.0;
        match (slot, self.is_indexed()) {
            (Some(slot), true) if plain => {
                let changed = self.rows.extent(slot) != 0.0;
                self.scaled.remove(&slot);
                self.rows.remove(self.position(index), 1);
                changed
            }
            (Some(slot), _) => {
                *self.rows.get_mut(slot) = row;
                self.track_scale(slot, row.shown);
                self.rows.set_extent(slot, extent)
            }
            (None, true) if plain => false,
            (None, true) => {
                let slots = self.rows.insert(self.position(index), [(row, extent)]);
                for slot in slots {
                    self.track_scale(slot, row.shown);
                }
                extent != 0.0
            }
            (None, false) => {
                unreachable!("invariant: keyed row {index} of {} has a slot", self.len())
            }
        }
    }

    fn track_scale(&mut self, slot: RowSlot, shown: f32) {
        if shown == 1.0 {
            self.scaled.remove(&slot);
        } else {
            self.scaled.insert(slot);
        }
    }

    fn rewrite(&mut self, slots: impl IntoIterator<Item = RowSlot>) {
        for slot in slots {
            let extent = self.extent(self.rows.get(slot));
            self.rows.set_extent(slot, extent);
        }
    }

    pub(crate) fn set_gap(&mut self, gap: f32) -> bool {
        if self.gap == gap {
            return false;
        }
        self.gap = gap;
        self.rewrite(self.scaled.iter().copied().collect::<Vec<_>>());
        true
    }

    pub(crate) fn sizing(&self) -> Sizing {
        self.sizing
    }

    pub(crate) fn set_sizing(&mut self, sizing: Sizing) -> bool {
        if self.sizing == sizing {
            return false;
        }
        let previous = std::mem::replace(&mut self.sizing, sizing);
        let affected: Vec<_> = match (previous, sizing) {
            (Sizing::Uniform(_), Sizing::Uniform(_)) => self.scaled.iter().copied().collect(),
            _ => self.rows.iter().map(|(slot, _)| slot).collect(),
        };
        self.rewrite(affected);
        true
    }

    pub(crate) fn change_width(&mut self) {
        self.width = self.width.wrapping_add(1);
    }

    pub(crate) fn offset_of(&self, index: usize) -> f64 {
        let index = index.min(self.len());
        self.step() * index as f64 + self.rows.prefix(self.position(index))
    }

    pub(crate) fn stride(&self, index: usize) -> f64 {
        self.step() + self.slot(index).map_or(0.0, |slot| self.rows.extent(slot))
    }

    pub(crate) fn total(&self) -> f64 {
        match self.len().checked_sub(1) {
            None => 0.0,
            Some(last) => {
                self.offset_of(last + 1) - f64::from(self.gap) * f64::from(self.row(last).shown)
            }
        }
    }

    pub(crate) fn index_at(&self, offset: f64) -> usize {
        if self.is_indexed() {
            let (mut low, mut high) = (0, self.len());
            while low < high {
                let middle = low + (high - low) / 2;
                if self.offset_of(middle + 1) <= offset {
                    low = middle + 1;
                } else {
                    high = middle;
                }
            }
            low
        } else {
            self.rows.index_at(offset, self.step())
        }
    }

    pub(crate) fn height(&self, index: usize) -> RowHeight {
        self.row(index).known_at(self.width)
    }

    pub(crate) fn natural_stride(&self, index: usize) -> f64 {
        self.natural(&self.row(index)) + f64::from(self.gap)
    }

    pub(crate) fn shown(&self, index: usize) -> f32 {
        self.row(index).shown
    }

    pub(crate) fn show(&mut self, index: usize, fraction: f32) -> bool {
        let row = self.row(index);
        if row.shown == fraction {
            return false;
        }
        self.write(
            index,
            Row {
                shown: fraction,
                ..row
            },
        );
        true
    }

    pub(crate) fn record(&mut self, index: usize, height: RowHeight, margins: (f32, f32)) -> bool {
        let row = Row {
            height,
            width: self.width,
            margins,
            ..self.row(index)
        };
        let px = height.px();
        let stride =
            f64::from(px) + f64::from(margins.0) + f64::from(margins.1) + f64::from(self.gap);
        if !px.is_finite() || px < 0.0 || !stride.is_finite() || stride < 0.0 {
            return false;
        }
        self.write(index, row)
    }

    pub(crate) fn hint(&mut self, index: usize, hint: RowHint, revised: bool) {
        let row = self.row(index);
        let told = row.told(hint, self.width, revised);
        if told != row {
            self.write(index, told);
        }
    }

    pub(crate) fn show_all(&mut self) {
        let scaled: Vec<_> = self.scaled.drain().collect();
        for slot in &scaled {
            self.rows.get_mut(*slot).shown = 1.0;
        }
        self.rewrite(scaled);
    }

    pub(crate) fn resize(&mut self, len: usize) {
        let kept = self.position(len);
        let excess = self.rows.len() - kept;
        for (slot, _) in self.rows.remove(kept, excess) {
            self.scaled.remove(&slot);
        }
        match &mut self.identity {
            Identity::Indexed(current) => *current = len,
            Identity::Keyed(_) => {
                unreachable!("invariant: keyed rows change length through an edit")
            }
        }
    }

    pub(crate) fn difference(
        &mut self,
        len: usize,
        mut key_of: impl FnMut(usize) -> u64,
    ) -> (Edit, Vec<u64>) {
        let mut listed = self.rows.iter();
        let mut before = 0;
        let mut first_differing = None;
        let mut old_rest = Vec::new();
        while before < len {
            let key = key_of(before);
            self.compared += 1;
            match listed.next() {
                Some((_, row)) if row.id == key => before += 1,
                row => {
                    first_differing = Some(key);
                    old_rest.extend(row.map(|(_, row)| row.id));
                    break;
                }
            }
        }
        old_rest.extend(listed.map(|(_, row)| row.id));
        let mut keys = Vec::with_capacity(len - before);
        keys.extend(first_differing);
        for index in before + keys.len()..len {
            keys.push(key_of(index));
        }
        let after = old_rest
            .iter()
            .rev()
            .zip(keys.iter().rev())
            .take_while(|(old, new)| {
                self.compared += 1;
                old == new
            })
            .count();
        keys.truncate(keys.len() - after);
        (
            Edit::replaced(self.rows.len(), before, keys.len(), after),
            keys,
        )
    }

    pub(crate) fn edit(
        &mut self,
        edit: &Edit,
        revised: bool,
        mut key_of: impl FnMut(usize) -> u64,
        mut hint_of: impl FnMut(usize) -> Result<RowHint, CollectionError>,
    ) -> Result<HashSet<u64>, CollectionError> {
        let Identity::Keyed(slots) = &self.identity else {
            unreachable!("invariant: indexed rows change length by resizing");
        };
        let removed = edit.removed(self.rows.len());
        let leaves = |index: usize| {
            let after = removed.partition_point(|range| range.end <= index);
            removed
                .get(after)
                .is_some_and(|range| range.contains(&index))
        };
        let mut added = Vec::new();
        let mut named = HashSet::new();
        let mut updated = Vec::new();
        for (at, piece) in edit.placed() {
            match piece {
                Piece::Added { len } => {
                    let mut rows = Vec::with_capacity(*len);
                    for index in at..at + len {
                        let key = key_of(index);
                        let previous = slots.get(&key).map(|slot| self.rows.index_of(*slot));
                        if !named.insert(key) || previous.is_some_and(|index| !leaves(index)) {
                            return Err(CollectionError::DuplicateKey);
                        }
                        rows.push((key, hint_of(index)?));
                    }
                    added.push((at, rows));
                }
                Piece::Kept {
                    from,
                    len,
                    updated: true,
                } => {
                    for (index, (_, row)) in (at..at + len).zip(self.rows.iter_from(*from)) {
                        self.compared += 1;
                        if row.id != key_of(index) {
                            return Err(CollectionError::ChangedKey { index });
                        }
                        updated.push((index, row.id, hint_of(index)?));
                    }
                }
                Piece::Kept { updated: false, .. } => {}
            }
        }
        let mut departed = HashMap::new();
        for range in removed.into_iter().rev() {
            for (slot, row) in self.rows.remove(range.start, range.len()) {
                self.scaled.remove(&slot);
                departed.insert(row.id, row);
            }
        }
        let (width, mut touched) = (self.width, HashSet::new());
        for (at, rows) in added {
            let rows: Vec<_> = rows
                .into_iter()
                .map(|(key, hint)| {
                    let row = match departed.get(&key) {
                        Some(row) => row.told(hint, width, revised),
                        None => Row::new(key, hint.px(), width),
                    };
                    (row, self.extent(&row))
                })
                .collect();
            let keys: Vec<_> = rows.iter().map(|(row, _)| (row.id, row.shown)).collect();
            let placed = self.rows.insert(at, rows);
            for (slot, (key, shown)) in placed.into_iter().zip(keys) {
                self.track_scale(slot, shown);
                departed.remove(&key);
                self.keyed_slots().insert(key, slot);
                touched.insert(key);
            }
        }
        for key in departed.keys() {
            self.keyed_slots().remove(key);
        }
        for (index, key, hint) in updated {
            self.hint(index, hint, true);
            touched.insert(key);
        }
        Ok(touched)
    }

    fn keyed_slots(&mut self) -> &mut HashMap<u64, RowSlot> {
        match &mut self.identity {
            Identity::Keyed(slots) => slots,
            Identity::Indexed(_) => {
                unreachable!("invariant: indexed rows have no key slots")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum RowHint {
    Supplied(RowHeight),
    Fallback(f32),
}

impl RowHint {
    fn px(self) -> RowHeight {
        match self {
            Self::Supplied(height) => height,
            Self::Fallback(px) => RowHeight::Estimated(px),
        }
    }
}

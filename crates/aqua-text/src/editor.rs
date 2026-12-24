use crate::layout::{CaretAffinity, CaretPosition, TextLayout};
use crate::model::TextModel;
use crate::navigation::WordBehavior;
use crate::selection::Selection;
use crate::style::LineMode;
use aqua_core::{PreeditClause, PreeditUnderline};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Debug)]
struct EditRecord {
    kind: EditKind,
    before: Cursors,
    after: Cursors,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Cursors {
    primary: Selection,
    others: Vec<Selection>,
}

impl From<Selection> for Cursors {
    fn from(primary: Selection) -> Self {
        Self {
            primary,
            others: Vec::new(),
        }
    }
}

fn touches(earlier: &Selection, later: &Selection) -> bool {
    let (earlier, later) = (earlier.range(), later.range());
    later.start < earlier.end
        || (later.start == earlier.end && (earlier.is_empty() || later.is_empty()))
}

fn oriented(range: std::ops::Range<usize>, forward: bool) -> Selection {
    if forward {
        Selection::new(range.start, range.end)
    } else {
        Selection::new(range.end, range.start)
    }
}

fn merged(primary: Selection, others: Vec<Selection>) -> Cursors {
    let mut all: Vec<(Selection, bool)> = others
        .into_iter()
        .map(|selection| (selection, false))
        .chain(std::iter::once((primary, true)))
        .collect();
    all.sort_by_key(|(selection, is_primary)| {
        (selection.range().start, selection.range().end, !is_primary)
    });
    let mut kept: Vec<(Selection, bool)> = Vec::with_capacity(all.len());
    for (selection, is_primary) in all {
        match kept.last_mut() {
            Some((last, last_primary)) if touches(last, &selection) => {
                let start = last.range().start.min(selection.range().start);
                let end = last.range().end.max(selection.range().end);
                let leader = if is_primary { selection } else { *last };
                *last = oriented(start..end, leader.caret >= leader.anchor);
                *last_primary |= is_primary;
            }
            _ => kept.push((selection, is_primary)),
        }
    }
    let primary = kept
        .iter()
        .find_map(|(selection, is_primary)| is_primary.then_some(*selection))
        .expect("invariant: merging keeps the primary cursor");
    Cursors {
        primary,
        others: kept
            .into_iter()
            .filter_map(|(selection, is_primary)| (!is_primary).then_some(selection))
            .collect(),
    }
}

#[derive(Clone, Debug)]
enum EditKind {
    Splices(Vec<Splice>),
    Insert {
        pos: usize,
        text: String,
    },
    Delete {
        pos: usize,
        text: String,
    },
    Replace {
        pos: usize,
        deleted: String,
        inserted: String,
    },
}

impl EditKind {
    fn fold_newlines(&mut self) {
        let fold = |text: &mut String| *text = text.replace('\n', " ");
        match self {
            Self::Splices(splices) => {
                for splice in splices {
                    fold(&mut splice.deleted);
                    fold(&mut splice.inserted);
                }
            }
            Self::Insert { text, .. } | Self::Delete { text, .. } => fold(text),
            Self::Replace {
                deleted, inserted, ..
            } => {
                fold(deleted);
                fold(inserted);
            }
        }
    }
}

#[derive(Clone, Debug)]
struct Replaced {
    pos: usize,
    deleted: String,
    before: Selection,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UndoDepth {
    Disabled,
    Limited(std::num::NonZeroUsize),
    Unlimited,
}

impl UndoDepth {
    pub const DEFAULT: Self =
        Self::Limited(std::num::NonZeroUsize::new(100).expect("100 is non-zero"));

    fn capacity(self) -> usize {
        match self {
            Self::Disabled => 0,
            Self::Limited(limit) => limit.get(),
            Self::Unlimited => usize::MAX,
        }
    }
}

impl Default for UndoDepth {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[derive(Clone, Debug)]
enum Kill {
    Empty,
    Held {
        text: String,
        revision: u64,
        cursors: Cursors,
    },
}

#[derive(Clone, Debug)]
enum Projection {
    Internal,
    Committed,
    Marked { base: String, before: Selection },
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Splice {
    pos: usize,
    deleted: String,
    inserted: String,
}

impl Splice {
    fn between(old: &str, new: &str) -> Option<Self> {
        if old == new {
            return None;
        }
        let prefix = old
            .char_indices()
            .zip(new.chars())
            .find(|((_, a), b)| a != b)
            .map_or(old.len().min(new.len()), |((index, _), _)| index);
        let suffix = old[prefix..]
            .chars()
            .rev()
            .zip(new[prefix..].chars().rev())
            .take_while(|(a, b)| a == b)
            .map(|(a, _)| a.len_utf8())
            .sum::<usize>();
        Some(Self {
            pos: prefix,
            deleted: old[prefix..old.len() - suffix].to_owned(),
            inserted: new[prefix..new.len() - suffix].to_owned(),
        })
    }

    fn map(&self, at: usize) -> usize {
        let end = self.pos + self.deleted.len();
        if at >= end {
            at - self.deleted.len() + self.inserted.len()
        } else if at > self.pos {
            self.pos + self.inserted.len()
        } else {
            at
        }
    }

    fn kind(self) -> EditKind {
        match (self.deleted.is_empty(), self.inserted.is_empty()) {
            (true, _) => EditKind::Insert {
                pos: self.pos,
                text: self.inserted,
            },
            (false, true) => EditKind::Delete {
                pos: self.pos,
                text: self.deleted,
            },
            (false, false) => EditKind::Replace {
                pos: self.pos,
                deleted: self.deleted,
                inserted: self.inserted,
            },
        }
    }
}

#[derive(Clone, Debug)]
struct Composition {
    start: usize,
    text: String,
    cursor: std::ops::Range<usize>,
    clauses: Vec<PreeditClause>,
    replaced: Option<Replaced>,
}

pub struct TextEditor {
    model: TextModel,
    selection: Selection,
    others: Vec<Selection>,
    line_mode: LineMode,
    ime: Option<Composition>,
    projection: Projection,
    undo_stack: Vec<EditRecord>,
    redo_stack: Vec<EditRecord>,
    undo_depth: UndoDepth,
    merge_typing: bool,
    vertical_column: Option<usize>,
    visual_goal: Option<f32>,
    caret_affinity: CaretAffinity,
    conventions: aqua_core::EditingConventions,
    kill: Kill,
}

impl TextEditor {
    pub fn new(line_mode: LineMode) -> Self {
        Self {
            model: TextModel::new(String::new()),
            selection: Selection::default(),
            others: Vec::new(),
            line_mode,
            ime: None,
            projection: Projection::Internal,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            undo_depth: UndoDepth::DEFAULT,
            merge_typing: false,
            vertical_column: None,
            visual_goal: None,
            caret_affinity: CaretAffinity::Downstream,
            conventions: aqua_core::EditingConventions::default(),
            kill: Kill::Empty,
        }
    }

    pub fn conventions(&self) -> aqua_core::EditingConventions {
        self.conventions
    }

    pub fn set_conventions(&mut self, conventions: aqua_core::EditingConventions) {
        self.conventions = conventions;
    }

    fn word_behavior(&self) -> WordBehavior {
        WordBehavior::for_conventions(self.conventions)
    }

    pub fn with_text(text: &str, line_mode: LineMode) -> Self {
        let mut ed = Self::new(line_mode);
        let text = ed.apply_line_policy(text);
        ed.model.set_text(text);
        ed
    }

    pub fn text(&self) -> &str {
        self.model.text()
    }

    pub fn display_text(&self) -> String {
        if !matches!(self.projection, Projection::Internal) {
            return self.model.text().to_owned();
        }
        match &self.ime {
            Some(c) => {
                let mut s = self.model.text().to_string();
                s.insert_str(c.start.min(s.len()), &c.text);
                s
            }
            None => self.model.text().to_string(),
        }
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn set_caret(&mut self, pos: usize) {
        self.set_selection(Selection::caret_at(pos));
    }

    pub fn set_selection(&mut self, selection: Selection) {
        self.cancel_composition();
        self.break_typing_group();
        let len = self.model.len_bytes();
        let anchor = snap_nearest(&self.model, selection.anchor.min(len));
        let caret = snap_nearest(&self.model, selection.caret.min(len));
        self.selection = Selection::new(anchor, caret);
        self.others.clear();
    }

    pub fn selections(&self) -> Vec<Selection> {
        let mut all = self.others.clone();
        all.push(self.selection);
        all.sort_by_key(|selection| selection.range().start);
        all
    }

    pub fn cursor_count(&self) -> usize {
        self.others.len() + 1
    }

    pub fn add_cursor(&mut self, at: usize) {
        self.add_selection(Selection::caret_at(at));
    }

    pub fn add_selection(&mut self, selection: Selection) {
        self.cancel_composition();
        self.break_typing_group();
        let len = self.model.len_bytes();
        let snapped = Selection::new(
            snap_nearest(&self.model, selection.anchor.min(len)),
            snap_nearest(&self.model, selection.caret.min(len)),
        );
        let mut others = std::mem::take(&mut self.others);
        others.push(self.selection);
        self.set_cursors(merged(snapped, others));
    }

    pub fn clear_extra_cursors(&mut self) -> bool {
        let had = !self.others.is_empty();
        self.others.clear();
        had
    }

    pub fn selected_texts(&self) -> Vec<&str> {
        self.selections()
            .into_iter()
            .filter(|selection| !selection.is_caret())
            .filter_map(|selection| self.model.text().get(selection.range()))
            .collect()
    }

    fn cursors(&self) -> Cursors {
        Cursors {
            primary: self.selection,
            others: self.others.clone(),
        }
    }

    fn set_cursors(&mut self, cursors: Cursors) {
        let len = self.model.len_bytes();
        let clamp = |mut selection: Selection| {
            selection.clamp(len);
            selection
        };
        let normal = merged(
            clamp(cursors.primary),
            cursors.others.into_iter().map(clamp).collect(),
        );
        self.selection = normal.primary;
        self.others = normal.others;
    }

    pub fn caret_position(&self) -> CaretPosition {
        CaretPosition {
            byte: self.selection.caret,
            affinity: self.caret_affinity,
        }
    }

    pub fn move_caret_position(&mut self, position: CaretPosition, extend: bool) {
        self.move_caret_to(position.byte, extend);
        self.caret_affinity = position.affinity;
    }

    pub fn settle_caret(&mut self, position: CaretPosition) {
        if self.selection.caret == position.byte {
            self.caret_affinity = position.affinity;
        }
    }

    pub fn line_mode(&self) -> LineMode {
        self.line_mode
    }

    pub fn set_line_mode(&mut self, mode: LineMode) {
        if mode == self.line_mode {
            return;
        }
        self.break_typing_group();
        self.line_mode = mode;
        if mode == LineMode::Single {
            self.cancel_composition();
            if self.model.text().contains('\n') {
                let clean: String = self.model.text().replace('\n', " ");
                self.model.set_text(clean);
                self.selection.clamp(self.model.len_bytes());
            }
            for record in self.undo_stack.iter_mut().chain(self.redo_stack.iter_mut()) {
                record.kind.fold_newlines();
            }
        }
    }

    pub fn revision(&self) -> u64 {
        self.model.revision()
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }

    pub fn undo_depth(&self) -> UndoDepth {
        self.undo_depth
    }

    pub fn set_undo_depth(&mut self, depth: UndoDepth) {
        self.undo_depth = depth;
        self.trim_history();
    }

    pub fn set_text(&mut self, text: &str) {
        self.cancel_composition();
        self.break_typing_group();
        let text = self.apply_line_policy(text);
        let Some(splice) = Splice::between(self.model.text(), &text) else {
            return;
        };
        let before = self.cursors();
        self.model.set_text(text);
        let len = self.model.len_bytes();
        let map = |selection: Selection| {
            Selection::new(
                snap_nearest(&self.model, splice.map(selection.anchor).min(len)),
                snap_nearest(&self.model, splice.map(selection.caret).min(len)),
            )
        };
        let mapped = merged(
            map(before.primary),
            before.others.iter().copied().map(map).collect(),
        );
        self.set_cursors(mapped);
        let after = self.cursors();
        self.push_record(EditRecord {
            kind: splice.kind(),
            before,
            after,
        });
        self.redo_stack.clear();
    }

    pub fn selected_text(&self) -> Option<&str> {
        if self.selection.is_caret() {
            return None;
        }
        let r = self.selection.range();
        self.model.text().get(r)
    }

    pub fn insert(&mut self, s: &str) -> usize {
        self.commit_composition_if_any_without_record();
        let s = self.apply_line_policy(s);
        if !self.others.is_empty() {
            return self.insert_each(&s);
        }
        if s.is_empty() && self.selection.is_caret() {
            return self.selection.caret;
        }
        self.reset_navigation();
        let merge_next = !s.contains(char::is_whitespace);
        let before = self.selection;
        let range = self.selection.range();
        let deleted = self.model.text()[range.clone()].to_owned();
        self.model.replace_exact(range.clone(), &s);
        let caret = snap_nearest(&self.model, range.start + s.len());
        self.selection.collapse_to(caret);
        if !deleted.is_empty() {
            if s.is_empty() {
                self.push_record(EditRecord {
                    kind: EditKind::Delete {
                        pos: range.start,
                        text: deleted,
                    },
                    before: before.into(),
                    after: Selection::caret_at(range.start).into(),
                });
            } else {
                self.push_record(EditRecord {
                    kind: EditKind::Replace {
                        pos: range.start,
                        deleted,
                        inserted: s,
                    },
                    before: before.into(),
                    after: Selection::caret_at(caret).into(),
                });
            }
        } else if !(self.try_merge_insert(range.start, &s, before, caret)) {
            self.push_record(EditRecord {
                kind: EditKind::Insert {
                    pos: range.start,
                    text: s,
                },
                before: before.into(),
                after: Selection::caret_at(caret).into(),
            });
        }
        self.merge_typing = merge_next;
        self.redo_stack.clear();
        caret
    }

    pub fn replace_range(&mut self, range: std::ops::Range<usize>, text: &str) -> bool {
        if self.is_composing() || range.start > range.end || range.end > self.text().len() {
            return false;
        }
        let before = self.selection;
        self.set_selection(Selection::new(range.start, range.end));
        let revision = self.revision();
        self.insert_paste(text);
        if self.revision() == revision {
            self.set_selection(before);
            return false;
        }
        if let Some(record) = self.undo_stack.last_mut() {
            record.before = before.into();
        }
        true
    }

    pub fn delete_backward(&mut self) -> bool {
        self.break_typing_group();
        if !self.others.is_empty() {
            return self.delete_each(|editor, at| editor.model.prev_grapheme(at));
        }
        if !self.selection.is_caret() {
            self.delete_selection();
            return true;
        }
        self.commit_composition_if_any_without_record();
        let caret = self.selection.caret;
        let prev = self.model.prev_grapheme(caret);
        if prev == caret {
            return false;
        }
        let before = self.selection;
        let removed = self.model.delete(prev..caret);
        self.selection.collapse_to(snap_nearest(&self.model, prev));
        self.push_record(EditRecord {
            kind: EditKind::Delete {
                pos: prev,
                text: removed,
            },
            before: before.into(),
            after: self.selection.into(),
        });
        self.redo_stack.clear();
        true
    }

    pub fn delete_forward(&mut self) -> bool {
        self.break_typing_group();
        if !self.others.is_empty() {
            return self.delete_each(|editor, at| editor.model.next_grapheme(at));
        }
        if !self.selection.is_caret() {
            self.delete_selection();
            return true;
        }
        self.commit_composition_if_any_without_record();
        let caret = self.selection.caret;
        let next = self.model.next_grapheme(caret);
        if next == caret {
            return false;
        }
        let before = self.selection;
        let removed = self.model.delete(caret..next);
        self.selection.collapse_to(snap_nearest(&self.model, caret));
        self.push_record(EditRecord {
            kind: EditKind::Delete {
                pos: caret,
                text: removed,
            },
            before: before.into(),
            after: self.selection.into(),
        });
        self.redo_stack.clear();
        true
    }

    pub fn delete_selection(&mut self) {
        self.break_typing_group();
        if !self.others.is_empty() {
            self.commit_composition_if_any_without_record();
            let ranges = self.selections().iter().map(Selection::range).collect();
            self.splice_each(ranges, "");
            return;
        }
        let range = self.selection.range();
        if range.is_empty() {
            return;
        }
        self.commit_composition_if_any_without_record();
        let before = self.selection;
        let removed = self.model.delete(range.clone());
        self.selection
            .collapse_to(snap_nearest(&self.model, range.start));
        self.push_record(EditRecord {
            kind: EditKind::Delete {
                pos: range.start,
                text: removed,
            },
            before: before.into(),
            after: self.selection.into(),
        });
        self.redo_stack.clear();
    }

    pub fn move_caret_to(&mut self, pos: usize, extend: bool) {
        self.cancel_composition();
        self.break_typing_group();
        let pos = snap_nearest(&self.model, pos.min(self.model.len_bytes()));
        self.others.clear();
        if extend {
            self.selection.extend_to(pos);
        } else {
            self.cancel_composition();
            self.selection.move_to(pos);
        }
    }

    fn move_each(&mut self, extend: bool, target: impl Fn(&Self, Selection) -> usize) {
        self.cancel_composition();
        self.break_typing_group();
        let len = self.model.len_bytes();
        let step = |selection: Selection| {
            let pos = snap_nearest(&self.model, target(self, selection).min(len));
            if extend {
                Selection::new(selection.anchor, pos)
            } else {
                Selection::caret_at(pos)
            }
        };
        let moved = merged(
            step(self.selection),
            self.others.iter().copied().map(step).collect(),
        );
        self.set_cursors(moved);
    }

    pub fn move_left(&mut self, extend: bool) {
        self.move_each(extend, |editor, selection| {
            if !extend && !selection.is_caret() {
                selection.range().start
            } else {
                editor.model.prev_grapheme(selection.caret)
            }
        });
    }

    pub fn move_right(&mut self, extend: bool) {
        self.move_each(extend, |editor, selection| {
            if !extend && !selection.is_caret() {
                selection.range().end
            } else {
                editor.model.next_grapheme(selection.caret)
            }
        });
    }

    pub fn move_word_left(&mut self, extend: bool) {
        self.move_each(extend, |editor, selection| {
            editor.model.prev_word(selection.caret)
        });
    }

    pub fn move_word_right(&mut self, extend: bool) {
        self.move_each(extend, |editor, selection| {
            editor
                .model
                .next_word(selection.caret, editor.word_behavior())
        });
    }

    pub fn move_to_start(&mut self, extend: bool) {
        self.move_caret_to(0, extend);
    }

    pub fn move_to_end(&mut self, extend: bool) {
        self.move_caret_to(self.model.len_bytes(), extend);
    }

    pub fn break_typing_group(&mut self) {
        self.merge_typing = false;
        self.reset_navigation();
    }

    fn reset_navigation(&mut self) {
        self.caret_affinity = CaretAffinity::Downstream;
        self.vertical_column = None;
        self.visual_goal = None;
    }

    pub fn insert_paste(&mut self, text: &str) -> usize {
        self.break_typing_group();
        let caret = self.insert(text);
        self.break_typing_group();
        caret
    }

    pub fn delete_word_backward(&mut self) -> bool {
        self.delete_word(true)
    }

    pub fn delete_word_forward(&mut self) -> bool {
        self.delete_word(false)
    }

    pub fn delete_to_line_boundary(&mut self, end: bool) -> bool {
        self.delete_toward(|editor, at| editor.line_boundary(at, end))
    }

    fn delete_word(&mut self, backward: bool) -> bool {
        self.delete_toward(|editor, at| {
            if backward {
                editor.model.prev_word(at)
            } else {
                editor.model.next_word(at, editor.word_behavior())
            }
        })
    }

    fn delete_toward(&mut self, target: impl Fn(&Self, usize) -> usize) -> bool {
        self.cancel_composition();
        if !self.others.is_empty() {
            return self.delete_each(target);
        }
        let before = self.selection;
        if self.selection.is_caret() {
            let at = self.selection.caret;
            let target = target(self, at);
            if target == at {
                return false;
            }
            self.selection.extend_to(target);
        }
        self.delete_selection();
        if let Some(record) = self.undo_stack.last_mut() {
            record.before = before.into();
        }
        true
    }

    fn delete_each(&mut self, target: impl Fn(&Self, usize) -> usize) -> bool {
        self.commit_composition_if_any_without_record();
        let ranges = self
            .selections()
            .into_iter()
            .map(|selection| {
                if selection.is_caret() {
                    let to = target(self, selection.caret);
                    selection.caret.min(to)..selection.caret.max(to)
                } else {
                    selection.range()
                }
            })
            .collect();
        self.splice_each(ranges, "")
    }

    fn insert_each(&mut self, s: &str) -> usize {
        self.reset_navigation();
        let merge_next = !s.contains(char::is_whitespace);
        if !self.try_merge_insert_each(s) {
            let ranges = self.selections().iter().map(Selection::range).collect();
            self.splice_each(ranges, s);
        }
        self.merge_typing = merge_next;
        self.selection.caret
    }

    fn splice_each(&mut self, ranges: Vec<std::ops::Range<usize>>, inserted: &str) -> bool {
        self.replace_each(
            ranges
                .into_iter()
                .map(|range| (range, inserted.to_owned()))
                .collect(),
        )
    }

    fn replace_each(&mut self, edits: Vec<(std::ops::Range<usize>, String)>) -> bool {
        let before = self.cursors();
        let mut spans: Vec<(std::ops::Range<usize>, String)> = Vec::with_capacity(edits.len());
        for (range, inserted) in edits {
            match spans.last_mut() {
                Some((last, last_inserted))
                    if range.start < last.end
                        || (range.start == last.end
                            && (range.is_empty() || last.start == last.end)) =>
                {
                    if inserted.is_empty() && last_inserted.is_empty() {
                        last.end = last.end.max(range.end);
                    }
                }
                _ => spans.push((range, inserted)),
            }
        }
        let splices: Vec<Splice> = spans
            .into_iter()
            .filter(|(range, inserted)| !range.is_empty() || !inserted.is_empty())
            .map(|(range, inserted)| Splice {
                pos: range.start,
                deleted: self.model.text()[range].to_owned(),
                inserted,
            })
            .collect();
        if splices.is_empty() {
            return false;
        }
        for splice in splices.iter().rev() {
            self.model.replace_exact(
                splice.pos..splice.pos + splice.deleted.len(),
                &splice.inserted,
            );
        }
        let len = self.model.len_bytes();
        let map = |selection: Selection| {
            let range = selection.range();
            let mut shift = 0isize;
            let mut owned = None;
            for splice in &splices {
                let end = splice.pos + splice.deleted.len();
                if splice.pos <= range.start && range.end <= end {
                    owned = Some(splice.pos.saturating_add_signed(shift) + splice.inserted.len());
                    break;
                }
                if end > range.start {
                    break;
                }
                shift += splice.inserted.len() as isize - splice.deleted.len() as isize;
            }
            let at = owned.unwrap_or_else(|| range.start.saturating_add_signed(shift));
            Selection::caret_at(snap_nearest(&self.model, at.min(len)))
        };
        let after = merged(
            map(before.primary),
            before.others.iter().copied().map(map).collect(),
        );
        self.set_cursors(after);
        let after = self.cursors();
        self.push_record(EditRecord {
            kind: EditKind::Splices(splices),
            before,
            after,
        });
        self.redo_stack.clear();
        true
    }

    fn try_merge_insert_each(&mut self, s: &str) -> bool {
        if !self.merge_typing || s.chars().count() != 1 {
            return false;
        }
        let carets: Vec<usize> = self
            .selections()
            .iter()
            .map(|selection| selection.caret)
            .collect();
        if self
            .selections()
            .iter()
            .any(|selection| !selection.is_caret())
        {
            return false;
        }
        let Some(EditRecord {
            kind: EditKind::Splices(splices),
            ..
        }) = self.undo_stack.last()
        else {
            return false;
        };
        let ends: Vec<usize> = splice_ends(splices);
        if ends != carets {
            return false;
        }
        for caret in carets.iter().rev() {
            self.model.replace_exact(*caret..*caret, s);
        }
        let shifted = |selection: Selection| {
            let index = carets
                .iter()
                .position(|caret| *caret == selection.caret)
                .expect("invariant: every cursor is one of the merged carets");
            Selection::caret_at(selection.caret + s.len() * (index + 1))
        };
        let after = merged(
            shifted(self.selection),
            self.others.iter().copied().map(shifted).collect(),
        );
        self.set_cursors(after);
        let after = self.cursors();
        let record = self
            .undo_stack
            .last_mut()
            .expect("invariant: the merged record is still on the undo stack");
        let EditKind::Splices(splices) = &mut record.kind else {
            unreachable!("invariant: the merged record holds splices");
        };
        for splice in splices.iter_mut() {
            splice.inserted.push_str(s);
        }
        record.after = after;
        self.redo_stack.clear();
        true
    }

    pub fn move_line_boundary(&mut self, end: bool, extend: bool) {
        self.move_each(extend, |editor, selection| {
            editor.line_boundary(selection.caret, end)
        });
    }

    pub fn killed_text(&self) -> &str {
        match &self.kill {
            Kill::Empty => "",
            Kill::Held { text, .. } => text,
        }
    }

    pub fn kill_to_paragraph_end(&mut self) -> bool {
        self.cancel_composition();
        self.break_typing_group();
        let ranges: Vec<std::ops::Range<usize>> = self
            .selections()
            .into_iter()
            .map(|selection| {
                if !selection.is_caret() {
                    return selection.range();
                }
                let at = selection.caret;
                let end = self.line_boundary(at, true);
                if end == at {
                    at..self.model.next_grapheme(at)
                } else {
                    at..end
                }
            })
            .filter(|range| !range.is_empty())
            .collect();
        if ranges.is_empty() {
            return false;
        }
        let killed = ranges
            .iter()
            .map(|range| &self.model.text()[range.clone()])
            .collect::<Vec<_>>()
            .join("\n");
        let appended = match std::mem::replace(&mut self.kill, Kill::Empty) {
            Kill::Held {
                text,
                revision,
                cursors,
            } if revision == self.revision() && cursors == self.cursors() => text + &killed,
            Kill::Held { .. } | Kill::Empty => killed,
        };
        let changed = self.splice_each(ranges, "");
        self.kill = Kill::Held {
            text: appended,
            revision: self.revision(),
            cursors: self.cursors(),
        };
        changed
    }

    pub fn yank(&mut self) -> bool {
        let text = self.killed_text().to_owned();
        if text.is_empty() {
            return false;
        }
        let revision = self.revision();
        self.insert_paste(&text);
        self.revision() != revision
    }

    pub fn transpose(&mut self) -> bool {
        self.cancel_composition();
        self.break_typing_group();
        let edits = self
            .selections()
            .into_iter()
            .filter(Selection::is_caret)
            .filter_map(|selection| self.transposition(selection.caret))
            .collect::<Vec<_>>();
        self.replace_each(edits)
    }

    fn transposition(&self, at: usize) -> Option<(std::ops::Range<usize>, String)> {
        let text = self.model.text();
        let at_paragraph_end = text[at..].chars().next().is_none_or(|c| c == '\n');
        let end = if at_paragraph_end {
            at
        } else {
            self.model.next_grapheme(at)
        };
        let middle = self.model.prev_grapheme(end);
        let start = self.model.prev_grapheme(middle);
        if start == middle || text[start..end].contains('\n') {
            return None;
        }
        Some((
            start..end,
            format!("{}{}", &text[middle..end], &text[start..middle]),
        ))
    }

    pub fn open_line(&mut self) -> bool {
        if self.line_mode == LineMode::Single {
            return false;
        }
        self.commit_composition_if_any_without_record();
        self.break_typing_group();
        let ranges = self.selections().iter().map(Selection::range).collect();
        if !self.splice_each(ranges, "\n") {
            return false;
        }
        let back = |selection: Selection| Selection::caret_at(selection.caret - 1);
        let opened = merged(
            back(self.selection),
            self.others.iter().copied().map(back).collect(),
        );
        self.set_cursors(opened);
        let after = self.cursors();
        if let Some(record) = self.undo_stack.last_mut() {
            record.after = after;
        }
        true
    }

    fn line_boundary(&self, at: usize, end: bool) -> usize {
        let text = self.text();
        if end {
            text[at..].find('\n').map_or(text.len(), |i| at + i)
        } else {
            text[..at].rfind('\n').map_or(0, |i| i + 1)
        }
    }

    pub fn move_paragraph(&mut self, down: bool, extend: bool) {
        self.move_vertical(!down, extend);
    }

    pub fn move_vertical(&mut self, up: bool, extend: bool) {
        let goal = self.vertical_column;
        let (_, column) = self.vertical_target(self.selection.caret, up, goal);
        self.move_each(extend, |editor, selection| {
            let goal = if selection == editor.selection {
                goal
            } else {
                None
            };
            editor.vertical_target(selection.caret, up, goal).0
        });
        self.vertical_column = Some(column);
    }

    fn vertical_target(&self, at: usize, up: bool, goal: Option<usize>) -> (usize, usize) {
        use unicode_segmentation::UnicodeSegmentation;
        let start = self.text()[..at].rfind('\n').map_or(0, |i| i + 1);
        let column = goal.unwrap_or_else(|| self.text()[start..at].graphemes(true).count());
        let text = self.text();
        let current_end = text[at..].find('\n').map_or(text.len(), |i| at + i);
        let row = if up {
            start.checked_sub(1).map(|end| {
                let begin = text[..end].rfind('\n').map_or(0, |i| i + 1);
                begin..end
            })
        } else if current_end < text.len() {
            let begin = current_end + 1;
            Some(begin..text[begin..].find('\n').map_or(text.len(), |i| begin + i))
        } else {
            None
        };
        let target = row.map_or(if up { 0 } else { text.len() }, |row| {
            text[row.clone()]
                .grapheme_indices(true)
                .nth(column)
                .map_or(row.end, |(i, _)| row.start + i)
        });
        (target, column)
    }

    pub fn move_lines(&mut self, up: bool, extend: bool, count: usize) {
        let boundary = if up { 0 } else { self.model.len_bytes() };
        for _ in 0..count {
            self.move_vertical(up, extend);
            if self.selection.caret == boundary && self.others.is_empty() {
                break;
            }
        }
    }

    pub fn move_visual_line(&mut self, layout: &TextLayout, up: bool, extend: bool) -> bool {
        self.move_visual(layout, extend, |layout, position, goal_x| {
            layout.vertical_position(position, up, goal_x)
        })
    }

    pub fn move_page(
        &mut self,
        layout: &TextLayout,
        up: bool,
        extend: bool,
        page_height: f32,
    ) -> bool {
        self.move_visual(layout, extend, |layout, position, goal_x| {
            let caret = layout.caret_position(position)?;
            let height = page_height.max(caret.height);
            let distance = if up { -height } else { height };
            layout.hit_position(goal_x, caret.y_top + caret.height * 0.5 + distance)
        })
    }

    fn move_visual(
        &mut self,
        layout: &TextLayout,
        extend: bool,
        target: impl Fn(&TextLayout, CaretPosition, f32) -> Option<CaretPosition>,
    ) -> bool {
        if self.is_composing() {
            return false;
        }
        let primary = self.caret_position();
        let Some(caret) = layout.caret_position(primary) else {
            return false;
        };
        let goal = self.visual_goal.unwrap_or(caret.x);
        let Some(landing) = target(layout, primary, goal) else {
            return false;
        };
        let step = |selection: Selection, position: CaretPosition| {
            let len = self.model.len_bytes();
            let at = snap_nearest(&self.model, position.byte.min(len));
            if extend {
                Selection::new(selection.anchor, at)
            } else {
                Selection::caret_at(at)
            }
        };
        let others = self
            .others
            .iter()
            .map(|selection| {
                let position = CaretPosition {
                    byte: selection.caret,
                    affinity: CaretAffinity::Downstream,
                };
                let landed = layout
                    .caret_position(position)
                    .and_then(|caret| target(layout, position, caret.x))
                    .unwrap_or(position);
                step(*selection, landed)
            })
            .collect();
        let moved = merged(step(self.selection, landing), others);
        self.break_typing_group();
        self.set_cursors(moved);
        if self.selection.caret == landing.byte {
            self.caret_affinity = landing.affinity;
        }
        self.visual_goal = Some(goal);
        true
    }

    pub fn select_all(&mut self) {
        self.cancel_composition();
        self.break_typing_group();
        self.selection = Selection::new(0, self.model.len_bytes());
        self.others.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        self.break_typing_group();
        let Some(rec) = self.undo_stack.pop() else {
            return false;
        };
        self.cancel_composition();
        match &rec.kind {
            EditKind::Splices(splices) => {
                let ends = splice_ends(splices);
                for (splice, end) in splices.iter().zip(ends).rev() {
                    let start = end - splice.inserted.len();
                    self.model.replace_exact(start..end, &splice.deleted);
                }
            }
            EditKind::Insert { pos, text } => {
                let end = pos + text.len();
                self.model.replace_exact(*pos..end, "");
            }
            EditKind::Delete { pos, text } => {
                self.model.replace_exact(*pos..*pos, text);
            }
            EditKind::Replace {
                pos,
                deleted,
                inserted,
            } => {
                let end = pos + inserted.len();
                self.model.replace_exact(*pos..end, "");
                self.model.replace_exact(*pos..*pos, deleted);
            }
        }
        self.set_cursors(rec.before.clone());
        self.redo_stack.push(rec);
        true
    }

    pub fn redo(&mut self) -> bool {
        self.break_typing_group();
        let Some(rec) = self.redo_stack.pop() else {
            return false;
        };
        self.cancel_composition();
        match &rec.kind {
            EditKind::Splices(splices) => {
                for splice in splices.iter().rev() {
                    self.model.replace_exact(
                        splice.pos..splice.pos + splice.deleted.len(),
                        &splice.inserted,
                    );
                }
            }
            EditKind::Insert { pos, text } => {
                self.model.replace_exact(*pos..*pos, text);
            }
            EditKind::Delete { pos, text } => {
                let end = pos + text.len();
                self.model.replace_exact(*pos..end, "");
            }
            EditKind::Replace {
                pos,
                deleted,
                inserted,
            } => {
                let end = pos + deleted.len();
                self.model.replace_exact(*pos..end, "");
                self.model.replace_exact(*pos..*pos, inserted);
            }
        }
        self.set_cursors(rec.after.clone());
        self.push_record(rec);
        true
    }

    pub fn is_composing(&self) -> bool {
        self.ime.is_some()
    }

    pub fn set_external_projection(
        &mut self,
        text: &str,
        selection: Selection,
        marked: Option<std::ops::Range<usize>>,
    ) -> bool {
        if selection.anchor > text.len()
            || selection.caret > text.len()
            || !text.is_char_boundary(selection.anchor)
            || !text.is_char_boundary(selection.caret)
        {
            return false;
        }
        let ime = if let Some(range) = marked {
            if range.start > range.end
                || text.get(range.clone()).is_none()
                || selection.anchor < range.start
                || selection.anchor > range.end
                || selection.caret < range.start
                || selection.caret > range.end
            {
                return false;
            }
            Some(Composition {
                start: range.start,
                text: text[range.clone()].to_owned(),
                cursor: selection.anchor - range.start..selection.caret - range.start,
                clauses: Vec::new(),
                replaced: None,
            })
        } else {
            None
        };
        if self.selection != selection || self.model.text() != text {
            self.reset_navigation();
        }
        let previous = std::mem::replace(&mut self.projection, Projection::Internal);
        let (base, before) = match previous {
            Projection::Marked { base, before } => (base, before),
            Projection::Internal | Projection::Committed => {
                (self.model.text().to_owned(), self.selection)
            }
        };
        self.model.set_text(text);
        self.selection = selection;
        self.others.clear();
        self.projection = match ime {
            Some(_) => {
                self.merge_typing = false;
                Projection::Marked { base, before }
            }
            None => {
                self.record_projection(&base, before);
                Projection::Committed
            }
        };
        self.ime = ime;
        true
    }

    fn record_projection(&mut self, base: &str, before: Selection) {
        let Some(splice) = Splice::between(base, self.model.text()) else {
            return;
        };
        let after = self.selection;
        let merge_next = !splice.inserted.contains(char::is_whitespace);
        let merged = splice.deleted.is_empty()
            && after.is_caret()
            && after.caret == splice.pos + splice.inserted.len()
            && self.try_merge_insert(splice.pos, &splice.inserted, before, after.caret);
        let pure_insert = splice.deleted.is_empty();
        if !merged {
            self.push_record(EditRecord {
                kind: splice.kind(),
                before: before.into(),
                after: after.into(),
            });
        }
        self.merge_typing = merge_next && pure_insert;
        self.redo_stack.clear();
    }

    pub fn set_composition(&mut self, text: &str, cursor: std::ops::Range<usize>) {
        self.set_styled_composition(text, cursor, &[]);
    }

    pub fn set_styled_composition(
        &mut self,
        text: &str,
        cursor: std::ops::Range<usize>,
        clauses: &[PreeditClause],
    ) {
        let text = self.apply_line_policy(text);
        self.others.clear();
        let carried = self.ime.take().and_then(|old| {
            let caret = self.selection.caret.min(self.model.len_bytes());
            if old.start == caret {
                Some(old)
            } else {
                self.restore_replaced(old.replaced, old.start);
                None
            }
        });
        let replaced = if !self.selection.is_caret() {
            let range = self.selection.range();
            let before = self.selection;
            let deleted = self.model.delete(range.clone());
            self.selection.collapse_to(range.start);
            self.redo_stack.clear();
            Some(Replaced {
                pos: range.start,
                deleted,
                before,
            })
        } else {
            carried.and_then(|old| old.replaced)
        };
        let start = self.selection.caret.min(self.model.len_bytes());
        let boundaries: Vec<usize> = text
            .grapheme_indices(true)
            .map(|(start, _)| start)
            .chain([text.len()])
            .collect();
        let snap = |at: usize| {
            let at = at.min(text.len());
            match boundaries.binary_search(&at) {
                Ok(_) => at,
                Err(i) => {
                    let (left, right) = (boundaries[i - 1], boundaries[i]);
                    if at - left <= right - at {
                        left
                    } else {
                        right
                    }
                }
            }
        };
        let cs = snap(cursor.start);
        let ce = snap(cursor.end);
        let mut clauses = clauses
            .iter()
            .map(|clause| PreeditClause {
                range: snap(clause.range.start)..snap(clause.range.end),
                underline: clause.underline,
            })
            .collect::<Vec<_>>();
        clauses.sort_by_key(|clause| clause.range.start);
        let mut covered = 0;
        clauses.retain_mut(|clause| {
            clause.range.start = clause.range.start.max(covered);
            covered = covered.max(clause.range.end);
            !clause.range.is_empty()
        });
        self.ime = Some(Composition {
            start,
            text,
            cursor: cs..ce,
            clauses,
            replaced,
        });
    }

    pub fn composition_clauses(&self) -> Vec<PreeditClause> {
        let Some(composition) = &self.ime else {
            return Vec::new();
        };
        let start = composition.start;
        match composition.clauses.is_empty() {
            true => vec![PreeditClause {
                range: start..start + composition.text.len(),
                underline: PreeditUnderline::Thin,
            }],
            false => composition
                .clauses
                .iter()
                .map(|clause| PreeditClause {
                    range: start + clause.range.start..start + clause.range.end,
                    underline: clause.underline,
                })
                .collect(),
        }
    }

    pub fn commit_composition(&mut self) -> bool {
        let Some(c) = self.ime.take() else {
            return false;
        };
        if let Projection::Marked { base, before } =
            std::mem::replace(&mut self.projection, Projection::Internal)
        {
            self.record_projection(&base, before);
            self.projection = Projection::Committed;
            return true;
        }
        if c.text.is_empty() {
            self.restore_replaced(c.replaced, c.start);
            return true;
        }
        self.model.replace_exact(c.start..c.start, &c.text);
        self.selection
            .collapse_to(snap_nearest(&self.model, c.start + c.text.len()));
        let after = self.selection;
        match c.replaced {
            Some(r) => self.push_record(EditRecord {
                kind: EditKind::Replace {
                    pos: r.pos,
                    deleted: r.deleted,
                    inserted: c.text,
                },
                before: r.before.into(),
                after: after.into(),
            }),
            None => self.push_record(EditRecord {
                kind: EditKind::Insert {
                    pos: c.start,
                    text: c.text,
                },
                before: Selection::caret_at(c.start).into(),
                after: after.into(),
            }),
        }
        self.redo_stack.clear();
        true
    }

    pub fn cancel_composition(&mut self) -> bool {
        let Some(c) = self.ime.take() else {
            return false;
        };
        if let Projection::Marked { base, before } =
            std::mem::replace(&mut self.projection, Projection::Internal)
        {
            self.model.set_text(base);
            self.selection = before;
            self.projection = Projection::Committed;
            return true;
        }
        self.restore_replaced(c.replaced, c.start);
        true
    }

    pub fn composition_range(&self) -> Option<std::ops::Range<usize>> {
        self.ime.as_ref().map(|c| c.start..c.start + c.text.len())
    }

    pub fn ime_caret(&self) -> usize {
        match &self.ime {
            Some(c) => c.start + c.cursor.end.min(c.text.len()),
            None => self.selection.caret,
        }
    }

    fn apply_line_policy(&self, s: &str) -> String {
        let normalized = s.replace("\r\n", "\n").replace('\r', "\n");
        if self.line_mode == LineMode::Single {
            normalized.replace('\n', " ")
        } else {
            normalized
        }
    }

    fn push_record(&mut self, rec: EditRecord) {
        self.undo_stack.push(rec);
        self.trim_history();
    }

    fn trim_history(&mut self) {
        let excess = self
            .undo_stack
            .len()
            .saturating_sub(self.undo_depth.capacity());
        self.undo_stack.drain(..excess);
        if self.undo_depth == UndoDepth::Disabled {
            self.redo_stack.clear();
        }
    }

    fn try_merge_insert(&mut self, pos: usize, s: &str, before: Selection, caret: usize) -> bool {
        if !self.merge_typing || s.chars().count() != 1 {
            return false;
        }
        let Some(last) = self.undo_stack.last_mut() else {
            return false;
        };
        match &mut last.kind {
            EditKind::Insert { pos: p, text } if *p + text.len() == pos => {
                text.push_str(s);
                last.after = Selection::caret_at(caret).into();
                let _ = before;
                true
            }
            _ => false,
        }
    }

    fn commit_composition_if_any_without_record(&mut self) {
        if matches!(self.projection, Projection::Marked { .. }) {
            self.commit_composition();
            return;
        }
        let Some(c) = self.ime.take() else {
            return;
        };
        if let Some(r) = c.replaced {
            self.selection
                .collapse_to(r.pos.min(self.model.len_bytes()));
            let after = self.selection;
            self.push_record(EditRecord {
                kind: EditKind::Delete {
                    pos: r.pos,
                    text: r.deleted,
                },
                before: r.before.into(),
                after: after.into(),
            });
        } else {
            self.selection
                .collapse_to(c.start.min(self.model.len_bytes()));
        }
        self.redo_stack.clear();
    }

    fn restore_replaced(&mut self, replaced: Option<Replaced>, fallback: usize) {
        match replaced {
            Some(r) => {
                self.model.replace_exact(r.pos..r.pos, &r.deleted);
                self.selection = r.before;
                self.selection.clamp(self.model.len_bytes());
            }
            None => self
                .selection
                .collapse_to(fallback.min(self.model.len_bytes())),
        }
    }
}

fn splice_ends(splices: &[Splice]) -> Vec<usize> {
    splices
        .iter()
        .scan(0isize, |shift, splice| {
            let start = splice.pos.checked_add_signed(*shift)?;
            *shift += splice.inserted.len() as isize - splice.deleted.len() as isize;
            Some(start + splice.inserted.len())
        })
        .collect()
}

fn snap_nearest(model: &TextModel, at: usize) -> usize {
    if model.is_grapheme_boundary(at) {
        return at;
    }
    let prev = model.prev_grapheme(at);
    let next = model.next_grapheme(at);
    if at - prev <= next - at {
        prev
    } else {
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grapheme_delete_removes_whole_cluster() {
        let mut ed = TextEditor::with_text("aéb", LineMode::Single);
        ed.move_to_end(false);
        ed.move_left(false);
        ed.move_left(false);
        assert!(ed.delete_forward());
        assert_eq!(ed.text(), "ab");
    }

    #[test]
    fn emoji_deleted_as_one() {
        let mut ed = TextEditor::with_text("a👨‍👩‍👧b", LineMode::Single);
        ed.move_to_end(false);
        ed.move_left(false);
        ed.move_left(false);
        ed.delete_forward();
        assert_eq!(ed.text(), "ab");
    }

    #[test]
    fn single_line_strips_newlines() {
        let mut ed = TextEditor::new(LineMode::Single);
        ed.insert("a\nb\rc");
        assert_eq!(ed.text(), "a b c");
    }

    #[test]
    fn multiline_keeps_newlines() {
        let mut ed = TextEditor::new(LineMode::Multi);
        ed.insert("a\nb");
        assert_eq!(ed.text(), "a\nb");
    }

    #[test]
    fn insert_replaces_selection() {
        let mut ed = TextEditor::with_text("hello world", LineMode::Single);
        ed.move_to_end(false);
        ed.move_word_left(true);
        assert_eq!(ed.selected_text(), Some("world"));
        ed.insert("there");
        assert_eq!(ed.text(), "hello there");
    }

    #[test]
    fn undo_redo_insert() {
        let mut ed = TextEditor::new(LineMode::Single);
        ed.insert("a");
        ed.insert("b");
        assert_eq!(ed.text(), "ab");
        assert!(ed.undo());
        assert_eq!(ed.text(), "");
        assert!(ed.redo());
        assert_eq!(ed.text(), "ab");
    }

    #[test]
    fn undo_redo_delete() {
        let mut ed = TextEditor::with_text("hello", LineMode::Single);
        ed.move_to_end(false);
        ed.delete_backward();
        assert_eq!(ed.text(), "hell");
        assert!(ed.undo());
        assert_eq!(ed.text(), "hello");
        assert!(ed.redo());
        assert_eq!(ed.text(), "hell");
    }

    #[test]
    fn typing_merges_but_replace_does_not() {
        let mut ed = TextEditor::new(LineMode::Single);
        ed.insert("ab");
        assert_eq!(ed.undo_len(), 1);
        ed.insert("c");
        assert_eq!(ed.undo_len(), 1);
        ed.select_all();
        ed.insert("z");
        assert_eq!(ed.undo_len(), 2);
        assert_eq!(ed.text(), "z");
    }

    #[test]
    fn replace_selection_is_single_undo_restoring_content_and_selection() {
        let mut ed = TextEditor::with_text("hello world", LineMode::Single);
        ed.move_to_end(false);
        ed.move_word_left(true);
        let sel_before = ed.selection();
        assert_eq!(ed.selected_text(), Some("world"));
        ed.insert("there");
        assert_eq!(ed.text(), "hello there");
        assert_eq!(ed.undo_len(), 1, "replace is one user operation");

        assert!(ed.undo());
        assert_eq!(ed.text(), "hello world");
        assert_eq!(
            ed.selection(),
            sel_before,
            "undo restores the selection too"
        );
        assert!(ed.redo());
        assert_eq!(ed.text(), "hello there");
        assert!(ed.selection().is_caret());
    }

    #[test]
    fn mode_change_to_single_keeps_history_without_newlines() {
        let mut ed = TextEditor::with_text("abc", LineMode::Multi);
        ed.move_to_end(false);
        ed.insert("d");
        assert_eq!(ed.text(), "abcd");
        ed.set_line_mode(LineMode::Single);
        assert!(ed.can_undo());
        assert!(ed.undo());
        assert_eq!(ed.text(), "abc");
    }

    #[test]
    fn ime_over_selection_commit_is_single_undo() {
        let mut ed = TextEditor::with_text("hello world", LineMode::Single);
        ed.move_to_end(false);
        ed.move_word_left(true);
        let sel_before = ed.selection();
        ed.set_composition("ワールド", 0..12);
        assert!(ed.is_composing());
        assert_eq!(ed.text(), "hello ");
        assert_eq!(ed.display_text(), "hello ワールド");

        assert!(ed.commit_composition());
        assert_eq!(ed.text(), "hello ワールド");
        assert_eq!(ed.undo_len(), 1, "commit is one user operation");
        assert!(ed.undo());
        assert_eq!(ed.text(), "hello world");
        assert_eq!(ed.selection(), sel_before);
        assert!(ed.redo());
        assert_eq!(ed.text(), "hello ワールド");
    }

    #[test]
    fn ime_over_selection_cancel_is_lossless() {
        let mut ed = TextEditor::with_text("hello world", LineMode::Single);
        ed.move_to_end(false);
        ed.move_word_left(true);
        ed.set_composition("あ", 0..3);
        assert!(ed.is_composing());
        assert!(ed.cancel_composition());
        assert!(!ed.is_composing());
        assert_eq!(ed.text(), "hello world", "cancel restores displaced text");
        assert_eq!(
            ed.selected_text(),
            Some("world"),
            "cancel restores the selection too"
        );
        assert!(!ed.can_undo(), "uncommitted composition leaves no history");
    }

    #[test]
    fn ime_update_then_cancel_restores_original() {
        let mut ed = TextEditor::with_text("hello world", LineMode::Single);
        ed.move_to_end(false);
        ed.move_word_left(true);
        ed.set_composition("あ", 0..3);
        ed.set_composition("あい", 0..6);
        assert_eq!(ed.display_text(), "hello あい");
        assert!(ed.cancel_composition());
        assert_eq!(ed.text(), "hello world");
        assert_eq!(ed.selected_text(), Some("world"));
    }

    #[test]
    fn keystroke_during_compose_flushes_displaced_text_to_history() {
        let mut ed = TextEditor::with_text("hello world", LineMode::Single);
        ed.move_to_end(false);
        ed.move_word_left(true);
        ed.set_composition("あ", 0..3);
        ed.insert("X");
        assert_eq!(ed.text(), "hello X");
        assert!(!ed.is_composing());
        assert!(ed.undo());
        assert_eq!(ed.text(), "hello ");
        assert!(ed.undo());
        assert_eq!(ed.text(), "hello world");
        assert_eq!(ed.selected_text(), Some("world"));
    }

    #[test]
    fn invalid_positions_are_grapheme_safe() {
        use crate::model::TextModel;
        let mut m = TextModel::new("ae\u{301}x");
        assert!(!m.is_grapheme_boundary(2));
        assert!(!m.is_grapheme_boundary(3));
        m.delete(2..3);
        assert_eq!(m.text(), "ax");
        m.insert(usize::MAX, "!");
        assert!(m.text().ends_with('!'));
        m.delete(usize::MAX..usize::MAX);
        assert_eq!(m.next_grapheme(usize::MAX), m.len_bytes());
        assert_eq!(m.prev_grapheme(usize::MAX), m.len_bytes() - "!".len());
        assert!(m.is_grapheme_boundary(0));

        let mut ed = TextEditor::new(LineMode::Single);
        assert!(!ed.delete_backward());
        assert!(!ed.delete_forward());
        assert!(!ed.undo());
        assert!(!ed.redo());
        ed.move_left(false);
        ed.move_right(false);
        assert_eq!(ed.selection(), Selection::caret_at(0));

        let mut ed2 = TextEditor::with_text("hi", LineMode::Single);
        ed2.move_to_end(false);
        ed2.set_composition("あ", 0..999);
        assert_eq!(ed2.ime_caret(), 2 + "あ".len());
        assert!(ed2.commit_composition());
        assert_eq!(ed2.text(), "hiあ");
    }

    #[test]
    fn ime_compose_commit_cancel() {
        let mut ed = TextEditor::with_text("hi", LineMode::Single);
        ed.move_to_end(false);
        ed.set_composition("あ", 0..1);
        assert!(ed.is_composing());
        assert_eq!(ed.display_text(), "hiあ");
        assert_eq!(ed.composition_range(), Some(2..5));
        assert!(ed.commit_composition());
        assert_eq!(ed.text(), "hiあ");
        assert!(!ed.is_composing());
        assert!(ed.undo());
        assert_eq!(ed.text(), "hi");

        ed.set_composition("x", 0..1);
        assert!(ed.cancel_composition());
        assert_eq!(ed.text(), "hi");
    }
}

#[cfg(test)]
mod setter_tests {
    use super::super::*;
    use crate::selection::Selection;

    #[test]
    fn set_caret_clamps_and_snaps_invalid_positions() {
        let mut ed = TextEditor::with_text("aéx", LineMode::Single);
        ed.set_caret(2);
        assert_eq!(ed.selection(), Selection::caret_at(1), "snaps to nearest");
        ed.set_caret(3);
        assert!(ed.selection().caret == 1 || ed.selection().caret == 4);
        ed.set_caret(usize::MAX);
        assert_eq!(ed.selection(), Selection::caret_at(ed.text().len()));
        assert!(!ed.can_undo());
        assert_eq!(ed.undo_len(), 0);
    }

    #[test]
    fn set_caret_snaps_emoji_as_one() {
        let mut ed = TextEditor::with_text("a👨‍👧b", LineMode::Single);
        let emoji_start = 1;
        let emoji_end = "a👨‍👧".len();
        assert!(emoji_end - emoji_start > 2);
        ed.set_caret(emoji_start + 2);
        let c = ed.selection().caret;
        assert!(
            c == emoji_start || c == emoji_end,
            "lands on a cluster edge, got {c}"
        );
        ed.insert("!");
        assert!(ed.text().starts_with("a👨‍👧") || ed.text().contains("👨‍👧"));
    }

    #[test]
    fn set_selection_preserves_anchor_caret_extend_semantics() {
        let mut ed = TextEditor::with_text("hello world", LineMode::Single);
        ed.set_selection(Selection::new(11, 6));
        assert_eq!(ed.selection(), Selection::new(11, 6));
        assert_eq!(ed.selected_text(), Some("world"));
        ed.set_selection(Selection::new(2, 9));
        assert_eq!(ed.selection(), Selection::new(2, 9));
        assert_eq!(ed.selected_text(), Some("llo wor"));
        ed.set_selection(Selection::new(usize::MAX, 0));
        assert_eq!(ed.selection(), Selection::new(ed.text().len(), 0));
        assert!(!ed.can_undo(), "placement never records history");
    }

    #[test]
    fn setters_cancel_composition_losslessly_without_history() {
        let mut ed = TextEditor::with_text("hello world", LineMode::Single);
        ed.move_to_end(false);
        ed.move_word_left(true);
        ed.set_composition("あ", 0..3);
        assert!(ed.is_composing());
        ed.set_caret(0);
        assert!(!ed.is_composing());
        assert_eq!(ed.text(), "hello world");
        assert_eq!(ed.selection(), Selection::caret_at(0));
        assert!(!ed.can_undo());
        let mut ed2 = TextEditor::with_text("hello world", LineMode::Single);
        ed2.move_to_end(false);
        ed2.move_word_left(true);
        ed2.set_composition("あ", 0..3);
        ed2.set_selection(Selection::new(0, 5));
        assert!(!ed2.is_composing());
        assert_eq!(ed2.text(), "hello world");
        assert_eq!(ed2.selected_text(), Some("hello"));
    }

    #[test]
    fn set_selection_mid_cluster_snaps_both_ends_independently() {
        let mut ed = TextEditor::with_text("xáy", LineMode::Single);
        ed.set_selection(Selection::new(2, 3));
        let r = ed.selection().range();
        assert!(r.start == 1 && r.end == 4, "got {r:?}");
        assert_eq!(ed.selected_text(), Some("á"));
    }
}

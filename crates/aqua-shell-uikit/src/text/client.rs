use aqua_core::PreeditClause;
use aqua_protocol::ImeTraits;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Utf16Range {
    pub start: usize,
    pub len: usize,
}

impl Utf16Range {
    #[must_use]
    pub fn between(a: usize, b: usize) -> Self {
        Self {
            start: a.min(b),
            len: a.abs_diff(b),
        }
    }

    #[must_use]
    pub fn end(self) -> usize {
        self.start + self.len
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Insertion {
    Typed,
    Taken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Deletion {
    Key,
    Taken,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ViewRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

pub trait TextInputClient {
    fn traits(&self) -> ImeTraits;
    fn area(&self) -> ViewRect;
    fn document_len(&self) -> usize;
    fn text(&self, range: Utf16Range) -> String;
    fn selected_range(&self) -> Utf16Range;
    fn marked_range(&self) -> Option<Utf16Range>;
    fn select(&mut self, range: Utf16Range);
    fn set_marked_text(&mut self, text: &str, clauses: Vec<PreeditClause>, selected: Utf16Range);
    fn unmark_text(&mut self);
    fn insert_text(&mut self, text: &str, replacement: Option<Utf16Range>) -> Insertion;
    fn delete_backward(&mut self) -> Deletion;
    fn caret_rect(&self, offset: usize) -> Option<ViewRect>;
    fn line_rects(&self, range: Utf16Range) -> Vec<ViewRect>;
    fn closest_offset(&self, point: (f64, f64)) -> usize;
    fn offset_on_next_line(&self, offset: usize, lines: isize) -> usize;
}

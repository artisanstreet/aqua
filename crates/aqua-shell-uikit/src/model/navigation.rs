use std::collections::BTreeMap;
use std::ops::Range;
use unicode_bidi::{utf16::ParagraphBidiInfo, Level};
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    LeftToRight,
    RightToLeft,
}

impl Direction {
    fn level(self) -> Level {
        match self {
            Self::LeftToRight => Level::ltr(),
            Self::RightToLeft => Level::rtl(),
        }
    }
}

#[derive(Default)]
pub struct Directions(BTreeMap<usize, Direction>);

struct Paragraph {
    start: usize,
    direction: Direction,
    characters: Vec<[usize; 2]>,
}

impl Paragraph {
    fn new(text: &[u16], stops: &[usize], base: Option<Direction>) -> Self {
        let start = stops[0];
        let end = stops[stops.len() - 1];
        let info = ParagraphBidiInfo::new(&text[start..end], base.map(Direction::level));
        let direction = match info.paragraph_level.is_rtl() {
            true => Direction::RightToLeft,
            false => Direction::LeftToRight,
        };
        let levels: Vec<_> = stops[..stops.len() - 1]
            .iter()
            .map(|at| info.levels[at - start])
            .collect();
        let characters = ParagraphBidiInfo::reorder_visual(&levels)
            .into_iter()
            .map(|i| match levels[i].is_rtl() {
                true => [stops[i + 1], stops[i]],
                false => [stops[i], stops[i + 1]],
            })
            .collect();
        Self {
            start,
            direction,
            characters,
        }
    }

    fn boundary(&self, at: usize, right: bool) -> Option<usize> {
        if self.characters.is_empty() {
            return (at == self.start).then_some(0);
        }
        let left_edge = || self.characters.iter().position(|edges| edges[0] == at);
        let right_edge = || {
            self.characters
                .iter()
                .position(|edges| edges[1] == at)
                .map(|i| i + 1)
        };
        match right {
            true => left_edge().or_else(right_edge),
            false => right_edge().or_else(left_edge),
        }
    }
}

pub struct Navigation {
    logical: Vec<usize>,
    paragraphs: Vec<Paragraph>,
}

impl Navigation {
    pub fn new(text: &str, overrides: &Directions) -> Self {
        let units: Vec<_> = text.encode_utf16().collect();
        let mut logical = vec![0];
        let mut paragraphs = Vec::new();
        let mut first = 0;
        let mut offset = 0;
        for cluster in text.graphemes(true) {
            if matches!(cluster, "\r" | "\n" | "\r\n" | "\u{2028}" | "\u{2029}") {
                paragraphs.push(Paragraph::new(
                    &units,
                    &logical[first..],
                    overrides.0.get(&paragraphs.len()).copied(),
                ));
                first = logical.len();
            }
            offset += cluster.encode_utf16().count();
            logical.push(offset);
        }
        paragraphs.push(Paragraph::new(
            &units,
            &logical[first..],
            overrides.0.get(&paragraphs.len()).copied(),
        ));
        Self {
            logical,
            paragraphs,
        }
    }

    fn paragraph(&self, at: usize) -> usize {
        self.paragraphs.partition_point(|p| p.start <= at) - 1
    }

    pub fn direction(&self, at: usize, backward: bool) -> Direction {
        let inside = at.saturating_sub(usize::from(backward));
        self.paragraphs[self.paragraph(inside)].direction
    }

    pub fn set_direction(
        &self,
        overrides: &mut Directions,
        range: Range<usize>,
        direction: Option<Direction>,
    ) {
        let last = range.end.saturating_sub(1).max(range.start);
        for index in self.paragraph(range.start)..=self.paragraph(last) {
            match direction {
                Some(direction) => {
                    overrides.0.insert(index, direction);
                }
                None => {
                    overrides.0.remove(&index);
                }
            }
        }
    }

    pub fn step(&self, at: usize, distance: isize) -> Option<usize> {
        let mut row = self.paragraph(at);
        let mut current = &self.paragraphs[row];
        let mut remaining = distance.unsigned_abs();
        let mut right = distance >= 0;
        let mut index = current.boundary(at, right)?;
        if remaining == 0 {
            return Some(at);
        }
        loop {
            let available = match right {
                true => current.characters.len() - index,
                false => index,
            };
            if remaining <= available {
                return Some(match right {
                    true => current.characters[index + remaining - 1][1],
                    false => current.characters[index - remaining][0],
                });
            }
            remaining -= available + 1;
            let forward = right == (current.direction == Direction::LeftToRight);
            row = if forward {
                row + 1
            } else {
                row.checked_sub(1)?
            };
            current = self.paragraphs.get(row)?;
            right = forward == (current.direction == Direction::LeftToRight);
            if remaining == 0 {
                let arrival = match right {
                    true => current.characters.first().map(|edges| edges[0]),
                    false => current.characters.last().map(|edges| edges[1]),
                };
                return Some(arrival.unwrap_or(current.start));
            }
            index = if right { 0 } else { current.characters.len() };
        }
    }

    pub fn visual_edge(&self, range: Range<usize>, right: bool) -> Option<usize> {
        if range.is_empty() {
            return self.position(range, 0);
        }
        let mut characters = self
            .paragraphs
            .iter()
            .flat_map(|p| &p.characters)
            .filter(|edges| {
                edges
                    .iter()
                    .all(|offset| (range.start..=range.end).contains(offset))
            });
        match right {
            true => characters.next_back().map(|edges| edges[1]),
            false => characters.next().map(|edges| edges[0]),
        }
    }

    pub fn adjacent(&self, at: usize, right: bool) -> Option<Range<usize>> {
        let paragraph = &self.paragraphs[self.paragraph(at)];
        let index = paragraph.boundary(at, right)?;
        let character = if right {
            Some(index)
        } else {
            index.checked_sub(1)
        }
        .and_then(|index| paragraph.characters.get(index));
        match character {
            Some([left, right]) => Some(*left.min(right)..*left.max(right)),
            None => {
                let next = self.step(at, if right { 1 } else { -1 })?;
                Some(at.min(next)..at.max(next))
            }
        }
    }

    fn index(&self, at: usize) -> Option<usize> {
        let i = self.logical.partition_point(|offset| *offset < at);
        (self.logical.get(i) == Some(&at)).then_some(i)
    }

    pub fn position(&self, range: Range<usize>, offset: usize) -> Option<usize> {
        let i = self.index(range.start)?.checked_add(offset)?;
        self.logical.get(i).copied().filter(|at| *at <= range.end)
    }

    pub fn offset(&self, range: Range<usize>, position: usize) -> Option<usize> {
        if position > range.end {
            return None;
        }
        self.index(position)?.checked_sub(self.index(range.start)?)
    }

    pub fn character(&self, at: usize) -> Option<Range<usize>> {
        let end = self
            .logical
            .partition_point(|boundary| *boundary <= at)
            .min(self.logical.len() - 1);
        Some(self.logical[end.checked_sub(1)?]..self.logical[end])
    }
}

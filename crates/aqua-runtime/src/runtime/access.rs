use super::*;
use aqua_protocol::{A11yLink, A11yRunContent, A11yText, A11yTextRun};
use unicode_segmentation::UnicodeSegmentation;

struct AccessLink {
    index: usize,
    label: String,
    bounds: Rect,
}

pub(super) struct AccessRuns {
    revision: u64,
    source: String,
    transform: aqua_core::Transform2D,
    scale: f32,
    ranges: Vec<aqua_text::TextInteractionRange>,
    runs: Vec<A11yTextRun>,
    links: Vec<AccessLink>,
}

impl AccessRuns {
    fn at(
        &self,
        origin: Point,
        selection: Option<(usize, usize)>,
        selection_enabled: bool,
        focused_link: Option<usize>,
    ) -> A11yText {
        let runs = self
            .runs
            .iter()
            .map(|run| A11yTextRun {
                bounds: run.bounds.translate(origin.x, origin.y),
                content: run.content.clone(),
            })
            .collect();
        let links = self
            .links
            .iter()
            .map(|link| A11yLink {
                label: link.label.clone(),
                bounds: link.bounds.translate(origin.x, origin.y),
                focused: focused_link == Some(link.index),
            })
            .collect();
        A11yText {
            runs,
            selection,
            selection_enabled,
            links,
        }
    }
}

impl Runtime {
    pub(super) fn text_accessibility(&self, node: NodeId) -> Option<A11yText> {
        let NodeKind::Text(text) = &self.tree.get(node)?.kind else {
            return None;
        };
        if text.password {
            return None;
        }
        let entry = self.text_runs.get(&node)?;
        let registry = self.runs.lock();
        let handle = registry.resolve(entry.run)?;
        let layout = handle.layout;
        let source = match text.is_placeholder() {
            true => String::new(),
            false => text.display_text(),
        };
        let padding = self.tree.padding(node)?;
        let transform = self.tree.visual_transform(node)?;
        let origin = Point::new(padding.left - entry.scroll_x, padding.top);
        let selection = match &text.backing {
            TextBacking::Editable(editor) if !editor.is_composing() => {
                let selection = editor.selection();
                Some((selection.anchor, selection.caret))
            }
            TextBacking::Static(_) => text
                .selection
                .map(|selection| (selection.anchor, selection.caret)),
            _ => None,
        };
        let position = transform.apply(origin);
        let position = Point::new(position.x * self.scale, position.y * self.scale);
        let linear = aqua_core::Transform2D {
            tx: 0.0,
            ty: 0.0,
            ..transform
        };
        let local_rect = |left: f32, top: f32, right: f32, bottom: f32| {
            let start = linear.apply(Point::new(left, top));
            let end = linear.apply(Point::new(right, bottom));
            Rect::from_edges(start.x, start.y, end.x, end.y)
        };
        let focused_link = self
            .tree
            .link_focus()
            .filter(|(owner, _)| *owner == node)
            .map(|(_, index)| index);
        let selection_enabled = text.is_editable() || text.selectable;
        let ranges = match text.is_editable() {
            true => &[][..],
            false => text.interaction_ranges.as_slice(),
        };
        if let Some(cached) = entry.access_runs.borrow().as_ref().filter(|cached| {
            cached.revision == handle.revision
                && cached.transform == linear
                && cached.scale == self.scale
                && cached.source == source
                && cached.ranges == ranges
        }) {
            return Some(cached.at(position, selection, selection_enabled, focused_link));
        }
        let geometry = layout.indexed_geometry()?;
        let links = ranges
            .iter()
            .enumerate()
            .filter_map(|(index, range)| {
                let label = source.get(range.range.clone())?.trim().to_owned();
                let bounds = geometry
                    .selection_rects(range.range.clone())
                    .into_iter()
                    .map(|rect| local_rect(rect.x, rect.y, rect.x + rect.w, rect.y + rect.h))
                    .reduce(Rect::union)?;
                Some(AccessLink {
                    index,
                    label,
                    bounds,
                })
            })
            .collect();
        let mut units = Vec::new();
        for (offset, grapheme) in source.grapheme_indices(true) {
            match u8::try_from(grapheme.len()) {
                Ok(_) => units.push((offset, grapheme)),
                Err(_) => units.extend(grapheme.char_indices().map(|(index, ch)| {
                    (
                        offset + index,
                        &source[offset + index..offset + index + ch.len_utf8()],
                    )
                })),
            }
        }
        let boundaries = aqua_text::navigation::WordBoundaries::new(&source);
        let mut word_starts = HashSet::from([0]);
        let mut word = 0;
        while word < source.len() {
            let next = boundaries.next_start(&source, word);
            if next <= word {
                break;
            }
            word_starts.insert(next);
            word = next;
        }
        let mut runs = Vec::<(Rect, A11yRunContent)>::new();
        let mut caret = geometry.caret(0)?;
        for (offset, unit) in units {
            let next = geometry.caret(offset + unit.len())?;
            let rtl = !unit.ends_with('\n') && next.y_top == caret.y_top && next.x < caret.x;
            let rect = geometry.first_rect(offset..offset + unit.len());
            let left = rect.map_or(caret.x, |rect| rect.x);
            let right = rect.map_or(caret.x, |rect| rect.x + rect.w);
            let bounds = local_rect(left, caret.y_top, right, caret.y_top + caret.height);
            let top = bounds.y;
            let new_run = runs.last().is_none_or(|(rect, run)| {
                run.character_lengths.len() >= 255
                    || run.rtl != rtl
                    || (rect.y - top).abs() > 0.01
                    || run.text.ends_with('\n')
            });
            if new_run {
                runs.push((
                    bounds,
                    A11yRunContent {
                        byte_start: offset,
                        rtl,
                        ..Default::default()
                    },
                ));
            }
            let (rect, run) = runs
                .last_mut()
                .expect("invariant: a grapheme starts or extends a run");
            if word_starts.contains(&offset) {
                run.word_starts.push(run.character_lengths.len() as u8);
            }
            run.text.push_str(unit);
            run.character_lengths.push(unit.len() as u8);
            *rect = rect.union(bounds);
            run.character_positions.push(bounds.x);
            run.character_widths.push(bounds.w);
            caret = next;
        }
        if runs.is_empty() {
            runs.push((
                local_rect(caret.x, caret.y_top, caret.x, caret.y_top + caret.height),
                A11yRunContent::default(),
            ));
        }
        let runs = runs
            .into_iter()
            .map(|(bounds, mut content)| {
                for (position, width) in content
                    .character_positions
                    .iter_mut()
                    .zip(&content.character_widths)
                {
                    *position = match content.rtl {
                        true => bounds.right() - *position - width,
                        false => *position - bounds.x,
                    };
                }
                A11yTextRun {
                    bounds,
                    content: content.into(),
                }
            })
            .collect();
        let cached = AccessRuns {
            revision: handle.revision,
            source,
            transform: linear,
            scale: self.scale,
            ranges: ranges.to_vec(),
            runs,
            links,
        };
        let text = cached.at(position, selection, selection_enabled, focused_link);
        *entry.access_runs.borrow_mut() = Some(cached);
        Some(text)
    }

    pub(super) fn apply_access_byte_selection(
        &mut self,
        node: NodeId,
        focus_node: NodeId,
        anchor_byte: usize,
        focus_byte: usize,
    ) {
        if node != focus_node {
            return;
        }
        let allowed = self.tree.get(node).is_some_and(|record| matches!(&record.kind, NodeKind::Text(text) if !text.password && (text.is_editable() || text.selectable)));
        if !allowed {
            return;
        }
        self.selection_from_access(node, Selection::new(anchor_byte, focus_byte));
    }
}

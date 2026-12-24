use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use aqua_core::{NodeId, Point, Rect};
use aqua_protocol::{
    A11yAction, A11yActionData, A11yActionRequest, A11yLink, A11yNode, A11yRunContent, A11yText,
    A11yTextRun, AccessRevision,
};
use aqua_text::Selection;
use aqua_ui::tree::{AccessibilityRequest, ActionEvent, ActionKind, NodeKind, TextBacking};
use unicode_segmentation::UnicodeSegmentation;

use super::Runtime;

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

const PAGE: f32 = 0.875;

impl Runtime {
    #[must_use]
    pub fn access_revision(&self) -> AccessRevision {
        let mut geometry = DefaultHasher::new();
        self.tree.access_geometry_revision().hash(&mut geometry);
        self.scale.to_bits().hash(&mut geometry);
        AccessRevision {
            values: self.tree.access_values_revision(),
            geometry: geometry.finish(),
        }
    }

    #[must_use]
    pub fn a11y_nodes(&self) -> Option<(NodeId, NodeId, Vec<A11yNode>)> {
        let root = self.tree.root()?;
        let focused = self.tree.focused().unwrap_or(root);
        let items = self
            .tree
            .emit_semantics()
            .into_iter()
            .map(|semantic| {
                let bounds = self.tree.visual_rect(semantic.node).map(|bounds| Rect {
                    x: bounds.x * self.scale,
                    y: bounds.y * self.scale,
                    w: bounds.w * self.scale,
                    h: bounds.h * self.scale,
                });
                let children = semantic.children.clone();
                let scroll = self.tree.scroll_offset(semantic.node).unwrap_or_default();
                A11yNode {
                    text: self.text_accessibility(semantic.node),
                    semantic,
                    bounds,
                    scroll: Point::new(scroll.x * self.scale, scroll.y * self.scale),
                    children,
                }
            })
            .collect();
        Some((root, focused, items))
    }

    pub(super) fn press(&mut self, node: NodeId) {
        let _ = self.tree.set_focused(Some(node));
        let kind = if self
            .tree
            .has_action(node, ActionKind::AccessibilityActivate)
        {
            ActionKind::AccessibilityActivate
        } else {
            ActionKind::Activate
        };
        self.tree.fire_action(ActionEvent {
            source: None,
            node,
            kind,
            text: None,
            focused: None,
            request: None,
        });
    }

    pub(super) fn apply_access(&mut self, request: &A11yActionRequest) {
        if self.tree.get(request.node).is_none()
            || self.tree.is_disabled(request.node)
            || !self.text_node_allowed(request.node)
        {
            return;
        }
        if request.action == A11yAction::ShowContextMenu
            && self
                .tree
                .has_action(request.node, ActionKind::ShowContextMenu)
        {
            self.tree.fire_action(ActionEvent {
                source: None,
                node: request.node,
                kind: ActionKind::ShowContextMenu,
                text: None,
                focused: None,
                request: None,
            });
            return;
        }
        if let Some(custom) = self.custom_access_request(request) {
            self.tree.fire_action(ActionEvent {
                source: None,
                node: request.node,
                kind: ActionKind::AccessibilityRequest,
                text: None,
                focused: None,
                request: Some(custom),
            });
            return;
        }
        match (&request.action, &request.data) {
            (A11yAction::ScrollIntoView, _) => {
                self.tree.scroll_into_view(request.node);
                return;
            }
            (A11yAction::Scroll(direction), _) => {
                self.scroll_page(request.node, *direction);
                return;
            }
            (A11yAction::SetScrollOffset, A11yActionData::ScrollOffset { x, y }) => {
                let scale = f64::from(self.scale.max(f32::MIN_POSITIVE));
                self.tree.scroll_to(
                    request.node,
                    Point::new((x / scale) as f32, (y / scale) as f32),
                );
                return;
            }
            _ => {}
        }
        if let Some(control) = self.tree.control(request.node) {
            let numeric = match control {
                aqua_ui::controls::Control::Slider(control) => Some((control.value, control.range)),
                aqua_ui::controls::Control::Resize(control) => Some((control.value, control.range)),
                _ => None,
            };
            if let Some((value, range)) = numeric {
                let next = match (&request.action, &request.data) {
                    (A11yAction::SetValue, A11yActionData::Numeric(value)) => Some(*value),
                    (A11yAction::SetValue, A11yActionData::Value(value)) => value.parse().ok(),
                    (A11yAction::Increment, _) => Some(value + range.step),
                    (A11yAction::Decrement, _) => Some(value - range.step),
                    _ => None,
                };
                if let Some(next) = next.filter(|value| value.is_finite()) {
                    self.tree.set_control_value(request.node, next);
                    return;
                }
            }
        }
        match request.action {
            A11yAction::Expand | A11yAction::Collapse => {
                let expand = request.action == A11yAction::Expand;
                if self.tree.control(request.node).is_some() {
                    self.tree.set_control_expanded(request.node, expand);
                    self.process_control_requests();
                } else if self.tree.interaction_semantics(request.node).expanded == Some(!expand)
                    && !self.tree.is_disabled(request.node)
                {
                    self.press(request.node);
                }
            }
            A11yAction::Focus => match request.data {
                A11yActionData::Custom(index) => {
                    if let Ok(index) = usize::try_from(index) {
                        self.tree.focus_link(request.node, index);
                    }
                }
                _ => {
                    let _ = self.tree.set_focused(Some(request.node));
                }
            },
            A11yAction::Press if !self.tree.is_disabled(request.node) => match request.data {
                A11yActionData::Custom(index) => {
                    if let Ok(index) = usize::try_from(index) {
                        self.tree.focus_link(request.node, index);
                        self.activate_link(request.node, index);
                    }
                }
                _ => self.press(request.node),
            },
            A11yAction::SetValue | A11yAction::ReplaceSelectedText => {
                if let A11yActionData::Value(value) = &request.data {
                    if request.action == A11yAction::SetValue
                        && self.tree.control(request.node).is_some()
                    {
                        if let Ok(number) = value.parse::<f64>() {
                            self.tree.set_control_value(request.node, number);
                        }
                        return;
                    }
                    let replace_all = request.action == A11yAction::SetValue;
                    let normalized: String = value
                        .replace("\r\n", "\n")
                        .replace('\r', "\n")
                        .chars()
                        .filter(|character| {
                            !character.is_control() || matches!(character, '\n' | '\t')
                        })
                        .collect();
                    let external =
                        self.tree
                            .get(request.node)
                            .and_then(|record| match &record.kind {
                                NodeKind::Text(text) if text.external_text_input => {
                                    Some(text.native_text_model.clone())
                                }
                                _ => None,
                            });
                    match external {
                        Some(Some(model)) if replace_all => return model.replace_all(&normalized),
                        Some(Some(model)) => return model.replace_utf16(&normalized, None),
                        Some(None) => return,
                        None => {}
                    }
                    let changed = self
                        .tree
                        .edit_text(request.node, |text| {
                            if let TextBacking::Editable(editor) = &mut text.backing {
                                if replace_all {
                                    editor.select_all();
                                }
                                editor.insert_paste(&normalized);
                                true
                            } else {
                                false
                            }
                        })
                        .unwrap_or(false);
                    if changed {
                        let text =
                            self.tree
                                .get(request.node)
                                .and_then(|record| match &record.kind {
                                    NodeKind::Text(text) => Some(text.text().to_owned()),
                                    _ => None,
                                });
                        self.tree.fire_action(ActionEvent {
                            source: None,
                            node: request.node,
                            kind: ActionKind::TextChanged,
                            text,
                            focused: None,
                            request: None,
                        });
                    }
                }
            }
            _ => {}
        }
        if let A11yActionData::TextSelection {
            focus_node,
            focus_index,
            anchor_index,
            ..
        } = &request.data
        {
            self.apply_access_selection(request.node, *focus_node, *anchor_index, *focus_index);
        }
        if let A11yActionData::TextByteSelection {
            anchor_node,
            anchor_byte,
            focus_node,
            focus_byte,
        } = request.data
            && request.node == anchor_node
        {
            self.apply_access_byte_selection(anchor_node, focus_node, anchor_byte, focus_byte);
        }
    }

    fn custom_access_request(&self, request: &A11yActionRequest) -> Option<AccessibilityRequest> {
        if !self
            .tree
            .has_action(request.node, ActionKind::AccessibilityRequest)
        {
            return None;
        }
        let ranged = self.tree.control(request.node).is_none()
            && self
                .tree
                .get(request.node)
                .is_some_and(|record| record.semantics.numeric_range.is_some());
        match (&request.action, &request.data) {
            (A11yAction::ShowContextMenu, _) => Some(AccessibilityRequest::ShowContextMenu),
            (A11yAction::Increment, _) if ranged => Some(AccessibilityRequest::Increment),
            (A11yAction::Decrement, _) if ranged => Some(AccessibilityRequest::Decrement),
            (A11yAction::SetValue, A11yActionData::Numeric(value)) if ranged => {
                Some(AccessibilityRequest::SetValue(*value))
            }
            (A11yAction::SetValue, A11yActionData::Value(value)) if ranged => value
                .trim()
                .parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .map(AccessibilityRequest::SetValue),
            _ => None,
        }
    }

    fn scroll_page(&mut self, node: NodeId, direction: aqua_protocol::A11yScroll) {
        let (Some(offset), Some(view)) = (self.tree.scroll_offset(node), self.tree.rect(node))
        else {
            return;
        };
        let (dx, dy) = match direction {
            aqua_protocol::A11yScroll::Up => (0.0, -view.h),
            aqua_protocol::A11yScroll::Down => (0.0, view.h),
            aqua_protocol::A11yScroll::Left => (-view.w, 0.0),
            aqua_protocol::A11yScroll::Right => (view.w, 0.0),
        };
        self.tree
            .scroll_to(node, Point::new(offset.x + dx * PAGE, offset.y + dy * PAGE));
    }

    pub(super) fn apply_access_selection(
        &mut self,
        node: NodeId,
        focus_node: NodeId,
        anchor_index: usize,
        focus_index: usize,
    ) {
        if focus_node != node {
            return;
        }
        let Some(NodeKind::Text(text)) = self.tree.get(node).map(|r| &r.kind) else {
            return;
        };
        if !text.is_editable() && !text.selectable {
            return;
        }
        let display = text.display_text();
        let to_byte = |char_index: usize| {
            display
                .char_indices()
                .nth(char_index)
                .map_or(display.len(), |(b, _)| b)
        };
        let selection = Selection::new(to_byte(anchor_index), to_byte(focus_index));
        self.selection_from_access(node, selection);
    }

    pub(super) fn text_accessibility(&self, node: NodeId) -> Option<A11yText> {
        let NodeKind::Text(text) = &self.tree.get(node)?.kind else {
            return None;
        };
        if text.password {
            return None;
        }
        let entry = self.text.entries.get(&node)?;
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

use std::collections::HashMap;

use aqua_text::document::{
    SelectionDocument, SelectionSource, SelectionSourceId, SourcePosition, SourceSlice,
};

fn source(id: u64, order: &[u64], text: &str, separator: &str) -> SelectionSource {
    SelectionSource {
        id: SelectionSourceId(id),
        order: order.to_vec(),
        text: text.into(),
        separator: separator.into(),
        copies: Vec::new(),
    }
}

fn position(source: u64, offset: usize) -> SourcePosition {
    SourcePosition {
        source: SelectionSourceId(source),
        offset,
    }
}

#[test]
fn copy_uses_source_order_and_includes_unmounted_rows_with_exact_separators() {
    let mut document = SelectionDocument::new();
    document
        .register(source(30, &[2], "third", "\n\n"))
        .unwrap();
    document.register(source(10, &[0], "first", "")).unwrap();
    document
        .register(source(20, &[1], "offscreen middle", "\n"))
        .unwrap();
    assert!(document.set_selection(position(10, 2), position(30, 3)));
    assert_eq!(
        document.selected_text().as_deref(),
        Some("rst\noffscreen middle\n\nthi")
    );
    assert!(document.set_selection(position(30, 3), position(10, 2)));
    assert_eq!(
        document.selected_text().as_deref(),
        Some("rst\noffscreen middle\n\nthi")
    );
    let rendered = SourceSlice {
        source: SelectionSourceId(30),
        range: 0..5,
    };
    assert_eq!(rendered.selected_range(&document), Some(0..3));
}

#[test]
fn source_slices_share_selection_without_duplicating_source_copy() {
    let mut document = SelectionDocument::new();
    document
        .register(source(1, &[0], "alpha beta gamma", ""))
        .unwrap();
    let first = SourceSlice {
        source: SelectionSourceId(1),
        range: 0..6,
    };
    let second = SourceSlice {
        source: SelectionSourceId(1),
        range: 6..16,
    };
    document.set_selection(first.position(2), second.position(7));
    assert_eq!(document.selected_text().as_deref(), Some("pha beta ga"));
    assert_eq!(first.selected_range(&document), Some(2..6));
    assert_eq!(second.selected_range(&document), Some(0..7));
}

#[test]
fn replacements_retain_stable_endpoints_and_clamp_to_graphemes() {
    let mut document = SelectionDocument::new();
    document.register(source(1, &[0], "abcdef", "")).unwrap();
    document.register(source(2, &[1], "second", "\n")).unwrap();
    document.set_selection(position(1, 2), position(2, 6));
    document.register(source(1, &[0], "a👩‍💻", "")).unwrap();
    assert_eq!(document.selection().unwrap().0.offset, 1);
    document.register(source(2, &[1], "z", "\n")).unwrap();
    assert_eq!(document.selected_text().as_deref(), Some("👩‍💻\nz"));
    assert!(document.unregister(SelectionSourceId(1)));
    assert_eq!(document.selection(), None);
}

#[test]
fn select_all_includes_empty_source_separators_and_rejects_unknown_endpoints() {
    let mut document = SelectionDocument::new();
    document.register(source(1, &[0], "a", "")).unwrap();
    document.register(source(2, &[1], "", "\n")).unwrap();
    document.register(source(3, &[2], "b", "\n")).unwrap();
    assert!(document.select_all());
    assert_eq!(document.selected_text().as_deref(), Some("a\n\nb"));
    let selection = document.selection();
    assert!(!document.set_selection(position(1, 0), position(99, 0)));
    assert_eq!(document.selection(), selection);
}

#[test]
fn copy_substitutions_preserve_literals_and_omit_partially_selected_slots() {
    use aqua_text::document::CopySubstitution;
    let mut document = SelectionDocument::new();
    let mut item = source(1, &[0], "before [swatch] after", "");
    item.copies = vec![CopySubstitution {
        range: 7..15,
        replacement: "#ff0000".into(),
    }];
    document.register(item).unwrap();
    document.select_all();
    assert_eq!(
        document.selected_text().as_deref(),
        Some("before #ff0000 after")
    );
    document.set_selection(position(1, 10), position(1, 21));
    assert_eq!(document.selected_text().as_deref(), Some(" after"));
    document.set_selection(position(1, 0), position(1, 11));
    assert_eq!(document.selected_text().as_deref(), Some("before "));
}

#[test]
fn copy_substitutions_are_sorted_and_can_remove_decorative_slots() {
    use aqua_text::document::CopySubstitution;
    let mut document = SelectionDocument::new();
    let mut item = source(1, &[0], "■ image ⓘ", "");
    item.copies = vec![
        CopySubstitution {
            range: "■ image ".len().."■ image ⓘ".len(),
            replacement: "".into(),
        },
        CopySubstitution {
            range: 0.."■".len(),
            replacement: "[preview]".into(),
        },
    ];
    document.register(item).unwrap();
    document.select_all();
    assert_eq!(
        document.selected_text().as_deref(),
        Some("[preview] image ")
    );
}

#[test]
fn malformed_copy_substitutions_are_rejected_without_partial_batch_registration() {
    use aqua_text::document::{CopySubstitution, SelectionSourceError};
    let mut document = SelectionDocument::new();
    document.register(source(1, &[0], "original", "")).unwrap();
    for range in [0..0, 0..99, 2..3] {
        let mut invalid = source(2, &[1], "a👩‍💻b", "\n");
        invalid.copies = vec![CopySubstitution {
            range,
            replacement: "alt".into(),
        }];
        assert!(matches!(
            document.register(invalid),
            Err(SelectionSourceError::InvalidCopyRange { .. })
        ));
        assert_eq!(document.source_ids(), &[SelectionSourceId(1)]);
    }
    let mut invalid = source(2, &[1], "abcdef", "\n");
    invalid.copies = vec![
        CopySubstitution {
            range: 0..3,
            replacement: "a".into(),
        },
        CopySubstitution {
            range: 2..4,
            replacement: "b".into(),
        },
    ];
    assert!(matches!(
        document.register_many([source(3, &[2], "new", "\n"), invalid]),
        Err(SelectionSourceError::OverlappingCopyRanges { .. })
    ));
    assert_eq!(document.source_ids(), &[SelectionSourceId(1)]);
}

struct Lcg(u64);

impl Lcg {
    fn below(&mut self, bound: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as usize % bound
    }

    fn source(&mut self, id: u64) -> SelectionSource {
        let order: Vec<u64> = (0..1 + self.below(3))
            .map(|_| self.below(5) as u64)
            .collect();
        let text = "abcdefgh"[..self.below(9)].to_owned();
        source(id, &order, &text, ["", "\n", "\n\n"][self.below(3)])
    }

    fn position(&mut self, document: &SelectionDocument) -> Option<SourcePosition> {
        let ids = document.source_ids();
        (!ids.is_empty())
            .then(|| ids[self.below(ids.len())])
            .map(|id| {
                let length = document.source(id).unwrap().text.len();
                position(id.0, self.below(length + 1))
            })
    }

    fn select(&mut self, document: &mut SelectionDocument) {
        if let (Some(anchor), Some(focus)) = (self.position(document), self.position(document)) {
            assert!(document.set_selection(anchor, focus));
        }
    }
}

fn copied(
    sources: &[SelectionSource],
    selection: Option<(SourcePosition, SourcePosition)>,
) -> Option<String> {
    let (anchor, focus) = selection?;
    let index = |position: SourcePosition| {
        sources
            .iter()
            .position(|source| source.id == position.source)
            .unwrap()
    };
    let (start, end) = if (index(anchor), anchor.offset) <= (index(focus), focus.offset) {
        (anchor, focus)
    } else {
        (focus, anchor)
    };
    let (first, last) = (index(start), index(end));
    let text: String = (first..=last)
        .map(|at| {
            let source = &sources[at];
            let from = if at == first { start.offset } else { 0 };
            let to = if at == last {
                end.offset
            } else {
                source.text.len()
            };
            let separator = if at == first { "" } else { &*source.separator };
            format!("{separator}{}", &source.text[from..to])
        })
        .collect();
    (start != end && !text.is_empty()).then_some(text)
}

#[test]
fn any_mix_of_registration_and_release_keeps_sources_sorted_and_copies_them_in_order() {
    let mut random = Lcg(7);
    let mut document = SelectionDocument::new();
    let mut expected: HashMap<u64, SelectionSource> = HashMap::new();
    for _ in 0..600 {
        let ids: Vec<u64> = (0..random.below(9))
            .map(|_| random.below(40) as u64)
            .collect();
        match random.below(4) {
            0 => {
                let present = ids
                    .iter()
                    .filter(|id| expected.remove(id).is_some())
                    .count();
                assert_eq!(
                    document.unregister_many(ids.into_iter().map(SelectionSourceId)),
                    present
                );
            }
            1 => {
                for id in ids {
                    assert_eq!(
                        document.unregister(SelectionSourceId(id)),
                        expected.remove(&id).is_some()
                    );
                }
            }
            2 => {
                for id in ids {
                    let source = random.source(id);
                    expected.insert(id, source.clone());
                    document.register(source).unwrap();
                }
            }
            _ => {
                let sources: Vec<_> = ids.into_iter().map(|id| random.source(id)).collect();
                expected.extend(sources.iter().map(|source| (source.id.0, source.clone())));
                document.register_many(sources).unwrap();
            }
        }
        if random.below(3) == 0 {
            random.select(&mut document);
        }
        let mut sorted: Vec<_> = expected.values().cloned().collect();
        sorted.sort_by(|left, right| (&left.order, left.id).cmp(&(&right.order, right.id)));
        let ids: Vec<_> = sorted.iter().map(|source| source.id).collect();
        assert_eq!(document.source_ids(), ids);
        assert_eq!(
            document.selected_text(),
            copied(&sorted, document.selection())
        );
    }
}

#[test]
fn releasing_sources_together_equals_releasing_them_one_at_a_time() {
    let mut random = Lcg(11);
    let mut lost_selections = 0;
    let mut kept_selections = 0;
    for _ in 0..300 {
        let count = 1 + random.below(30);
        let sources: Vec<_> = (0..count as u64).map(|id| random.source(id)).collect();
        let mut together = SelectionDocument::new();
        together.register_many(sources.iter().cloned()).unwrap();
        random.select(&mut together);
        let (anchor, focus) = together.selection().unwrap();
        let mut separate = SelectionDocument::new();
        separate.register_many(sources).unwrap();
        assert!(separate.set_selection(anchor, focus));

        let mut released: Vec<_> = (0..random.below(count + 4))
            .map(|_| SelectionSourceId(random.below(count + 3) as u64))
            .collect();
        if random.below(4) == 0 {
            released.extend([anchor.source, focus.source]);
        }
        let removed = released
            .iter()
            .filter(|id| separate.unregister(**id))
            .count();
        assert_eq!(together.unregister_many(released), removed);

        assert_eq!(together.source_ids(), separate.source_ids());
        assert_eq!(together.selection(), separate.selection());
        assert_eq!(together.selected_text(), separate.selected_text());
        for id in together.source_ids() {
            assert_eq!(together.range_for(*id), separate.range_for(*id));
        }
        match together.selection() {
            Some(_) => kept_selections += 1,
            None => lost_selections += 1,
        }
    }
    assert!(lost_selections > 50 && kept_selections > 50);
}

#[test]
fn the_order_is_rebuilt_once_per_release_and_never_for_sources_that_keep_their_place() {
    let lines = |text: &str| -> Vec<_> {
        (0..500)
            .map(|line| source(line, &[3, line], text, "\n"))
            .collect()
    };
    let mut document = SelectionDocument::new();
    document.register_many(lines("first")).unwrap();
    assert_eq!(document.take_order_updates(), 1);
    document.register_many(lines("second")).unwrap();
    assert_eq!(document.take_order_updates(), 0);
    assert_eq!(
        document.unregister_many((600..700).map(SelectionSourceId)),
        0
    );
    assert_eq!(document.take_order_updates(), 0);
    assert_eq!(
        document.unregister_many((0..450).map(SelectionSourceId)),
        450
    );
    assert_eq!(document.take_order_updates(), 1);
}

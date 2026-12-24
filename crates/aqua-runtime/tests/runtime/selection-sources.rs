use std::sync::Arc;

use aqua_core::{
    InputEvent, Key, KeyEvent, Modifiers, Point, PointerButton, PointerDetail, PointerEvent,
    PointerKind,
};
use aqua_runtime::{Runtime, RuntimeError};
use aqua_text::{
    document::{
        CopySubstitution, SelectionDocumentId, SelectionSource, SelectionSourceId, SourcePosition,
        SourceSelection, SourceSlice,
    },
    Selection, SharedFonts, SharedRuns,
};
use aqua_ui::{
    element::{
        ui::{Container, Text},
        Element,
    },
    style::{px, Axis, Style},
    tree::NodeKind,
};

#[test]
fn declared_source_substitutions_copy_inline_slot_literals() {
    let mut app = Runtime::new(SharedFonts::new(), SharedRuns::new());
    app.register_selection_source(SelectionSource {
        id: SelectionSourceId(1),
        order: vec![0],
        text: Arc::from("paint ■ image ◇"),
        separator: Arc::from(""),
        copies: vec![
            CopySubstitution {
                range: 6..9,
                replacement: Arc::from("#ff0000"),
            },
            CopySubstitution {
                range: 16..19,
                replacement: Arc::from("image.png"),
            },
        ],
    })
    .unwrap();
    app.mount(|_| {
        Text::builder()
            .arg("paint ■ image ◇")
            .selection_source(SourceSlice {
                source: SelectionSourceId(1),
                range: 0..19,
            })
            .style(Style::new().width(px(300.0)).height(px(40.0)))
            .build()
    })
    .unwrap();
    app.set_viewport(400.0, 200.0, 1.0);
    app.build_frame().unwrap();
    app.handle_input(&InputEvent::PointerDown(
        PointerEvent {
            contact: 0,
            kind: PointerKind::Mouse,
            position: Point::new(4.0, 8.0),
            buttons: 1,
            detail: PointerDetail::NOT_REPORTED,
        },
        PointerButton::Primary,
    ));
    app.handle_input(&InputEvent::KeyDown(KeyEvent {
        key: Key::Char('a'),
        modifiers: Modifiers::CONTROL,
        repeat: false,
    }));
    assert_eq!(
        app.selected_text().as_deref(),
        Some("paint #ff0000 image image.png")
    );
}

#[test]
fn dispose_releases_active_and_inactive_registered_sources_and_rejects_remount() {
    let text: Arc<str> = Arc::from("a retained source document");
    let mut app = Runtime::new(SharedFonts::new(), SharedRuns::new());
    for document in [SelectionDocumentId(0), SelectionDocumentId(1)] {
        app.register_selection_source_in(
            document,
            SelectionSource {
                id: SelectionSourceId(0),
                order: vec![0],
                text: text.clone(),
                separator: Arc::from(""),
                copies: Vec::new(),
            },
        )
        .unwrap();
    }
    assert_eq!(Arc::strong_count(&text), 3);
    app.mount(|_| {
        Text::builder()
            .arg("a retained source document")
            .selection_source(SourceSlice {
                source: SelectionSourceId(0),
                range: 0..text.len(),
            })
            .build()
    })
    .unwrap();
    app.dispose();
    assert_eq!(Arc::strong_count(&text), 1);
    assert!(matches!(
        app.mount(|_| Text::builder().arg("new").build()),
        Err(RuntimeError::Disposed)
    ));
    assert!(matches!(app.build_frame(), Err(RuntimeError::Disposed)));
    app.dispose();
    assert_eq!(Arc::strong_count(&text), 1);
}

#[test]
fn prepared_row_registration_is_atomic_across_documents() {
    use aqua_ui::collection::{List, PreparedCollectionRow};
    use std::cell::Cell;
    use std::rc::Rc;

    let valid: Arc<str> = Arc::from("valid body");
    let invalid: Arc<str> = Arc::from("other body");
    let failure = Rc::new(Cell::new(true));
    let mut app = Runtime::new(SharedFonts::new(), SharedRuns::new());
    let first = Arc::clone(&valid);
    let second = Arc::clone(&invalid);
    let should_fail = Rc::clone(&failure);
    app.mount(move |_| {
        let first = Arc::clone(&first);
        let second = Arc::clone(&second);
        let should_fail = Rc::clone(&should_fail);
        List::new()
            .items([0usize])
            .key(|index| *index)
            .try_row(move |_| {
                Ok(PreparedCollectionRow {
                    element: Text::builder().arg("valid body").build(),
                    selection_sources: vec![
                        (
                            SelectionDocumentId(11),
                            SelectionSource {
                                id: SelectionSourceId(1),
                                order: vec![1],
                                text: Arc::clone(&first),
                                separator: Arc::from(""),
                                copies: Vec::new(),
                            },
                        ),
                        (
                            SelectionDocumentId(12),
                            SelectionSource {
                                id: SelectionSourceId(2),
                                order: vec![2],
                                text: Arc::clone(&second),
                                separator: Arc::from(""),
                                copies: if should_fail.get() {
                                    vec![CopySubstitution {
                                        range: 0..999,
                                        replacement: Arc::from("x"),
                                    }]
                                } else {
                                    Vec::new()
                                },
                            },
                        ),
                    ],
                })
            })
            .virtualize()
            .build()
    })
    .unwrap();
    app.set_viewport(200.0, 100.0, 1.0);
    let before = Arc::strong_count(&valid);
    assert!(app.build_frame().is_err());
    assert_eq!(Arc::strong_count(&valid), before);
    failure.set(false);
    app.build_frame().unwrap();
    assert!(Arc::strong_count(&valid) > before);
    assert!(app.unregister_selection_source_in(SelectionDocumentId(11), SelectionSourceId(1)));
    assert!(app.unregister_selection_source_in(SelectionDocumentId(12), SelectionSourceId(2)));
}

#[test]
fn shared_batches_retry_atomically_and_reregister_after_removal() {
    use aqua_ui::collection::{
        BatchedCollectionRow, List, SelectionBatchOwner, SelectionSourceBatch,
    };
    use std::cell::RefCell;
    use std::rc::Rc;

    let first_owner = SelectionBatchOwner::new();
    let second_owner = SelectionBatchOwner::new();
    let first_text: Arc<str> = Arc::from("first body");
    let second_text: Arc<str> = Arc::from("second body");
    let source = |id, text: Arc<str>, invalid| SelectionSource {
        id: SelectionSourceId(id),
        order: vec![id],
        text,
        separator: Arc::from(""),
        copies: if invalid {
            vec![CopySubstitution {
                range: 0..999,
                replacement: Arc::from("x"),
            }]
        } else {
            Vec::new()
        },
    };
    let first = Arc::new(SelectionSourceBatch::new(
        SelectionDocumentId(21),
        first_owner,
        1,
        Arc::from([source(1, Arc::clone(&first_text), false)]),
    ));
    let invalid = Arc::new(SelectionSourceBatch::new(
        SelectionDocumentId(22),
        second_owner,
        1,
        Arc::from([source(2, Arc::clone(&second_text), true)]),
    ));
    let batches = Rc::new(RefCell::new(vec![Arc::clone(&first), invalid]));
    let row_batches = Rc::clone(&batches);
    let mut app = Runtime::new(SharedFonts::new(), SharedRuns::new());
    app.mount(move |_| {
        List::new()
            .items(0..1000usize)
            .key(|index| *index)
            .try_batched_row(move |index| {
                Ok(BatchedCollectionRow {
                    element: Text::builder().arg(format!("row-{index}")).build(),
                    batches: row_batches.borrow().clone(),
                })
            })
            .virtualize()
            .build()
    })
    .unwrap();
    app.set_viewport(200.0, 100.0, 1.0);
    let before = Arc::strong_count(&first_text);
    assert!(app.build_frame().is_err());
    assert_eq!(Arc::strong_count(&first_text), before);
    batches.borrow_mut()[1] = Arc::new(SelectionSourceBatch::new(
        SelectionDocumentId(22),
        second_owner,
        2,
        Arc::from([source(2, Arc::clone(&second_text), false)]),
    ));
    app.build_frame().unwrap();
    assert!(Arc::strong_count(&first_text) > before);
    assert!(app.unregister_selection_source_in(SelectionDocumentId(21), SelectionSourceId(1)));
    let root = app.tree().root().unwrap();
    assert!(app.tree_mut().scroll_to(root, Point::new(0.0, 5000.0)));
    app.build_frame().unwrap();
    assert!(app.unregister_selection_source_in(SelectionDocumentId(21), SelectionSourceId(1)));
    app.release_selection_batch_owner(SelectionDocumentId(22), second_owner);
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
}

fn two_line_source(id: u64) -> SelectionSource {
    SelectionSource {
        id: SelectionSourceId(id),
        order: vec![id % 3, id],
        text: Arc::from(format!("upper {id:02} lower {id:02}")),
        separator: Arc::from("\n"),
        copies: Vec::new(),
    }
}

fn split_source_leaves(document: SelectionDocumentId, id: u64) -> [Element; 2] {
    let source = two_line_source(id);
    [0..9, 9..17].map(|range| {
        Text::builder()
            .arg(&source.text[range.clone()])
            .selection_source_in(
                document,
                SourceSlice {
                    source: source.id,
                    range,
                },
            )
            .style(Style::new().width(px(300.0)).height(px(20.0)))
            .build()
    })
}

fn two_document_page(sources: u64) -> Runtime {
    let mut app = Runtime::new(SharedFonts::new(), SharedRuns::new());
    let documents = [SelectionDocumentId(1), SelectionDocumentId(2)];
    for document in documents {
        app.register_selection_sources_in(document, (0..sources).map(two_line_source))
            .unwrap();
    }
    app.mount(move |_| {
        Container::new()
            .style(Style::new().axis(Axis::Row))
            .children(documents.map(|document| {
                Container::new()
                    .style(Style::new().axis(Axis::Column))
                    .children((0..sources).flat_map(|id| split_source_leaves(document, id)))
                    .build()
            }))
            .build()
    })
    .unwrap();
    app.set_viewport(600.0, sources as f32 * 40.0, 1.0);
    app.build_frame().unwrap();
    app
}

fn drag(app: &mut Runtime, from: Point, to: Point, time: f64) {
    let pointer = |position, buttons| PointerEvent {
        contact: 0,
        kind: PointerKind::Mouse,
        position,
        buttons,
        detail: PointerDetail::NOT_REPORTED,
    };
    app.advance_clock(time);
    app.handle_input(&InputEvent::PointerDown(
        pointer(from, 1),
        PointerButton::Primary,
    ));
    app.handle_input(&InputEvent::PointerMove(pointer(to, 1)));
    app.handle_input(&InputEvent::PointerUp(
        pointer(to, 0),
        PointerButton::Primary,
    ));
}

fn painted(app: &Runtime) -> Vec<Option<Selection>> {
    app.tree()
        .traverse()
        .into_iter()
        .filter_map(|node| match &app.tree().get(node).unwrap().kind {
            NodeKind::Text(text) => Some(text.selection),
            _ => None,
        })
        .collect()
}

fn assert_same_selection(left: &Runtime, right: &Runtime) {
    assert_eq!(left.source_selection(), right.source_selection());
    assert_eq!(left.selected_text(), right.selected_text());
    assert_eq!(painted(left), painted(right));
}

#[test]
fn releasing_sources_together_paints_and_copies_like_releasing_them_one_at_a_time() {
    const SOURCES: usize = 12;
    let mut random = Lcg(5);
    let mut together = two_document_page(SOURCES as u64);
    let mut separate = two_document_page(SOURCES as u64);
    let (mut lost, mut kept) = (0, 0);
    for round in 1..120 {
        let column = random.below(2);
        let document = SelectionDocumentId(1 + column as u64);
        let mut point = || {
            Point::new(
                column as f32 * 300.0 + random.below(80) as f32,
                random.below(SOURCES * 40) as f32,
            )
        };
        let (from, to) = (point(), point());
        for app in [&mut together, &mut separate] {
            drag(app, from, to, f64::from(round) * 2.0);
        }
        assert_same_selection(&together, &separate);
        let selected_before = together.source_selection().is_some();

        let released: Vec<_> = (0..random.below(6))
            .map(|_| SelectionSourceId(random.below(SOURCES + 2) as u64))
            .collect();
        let removed = released
            .iter()
            .filter(|id| separate.unregister_selection_source_in(document, **id))
            .count();
        assert_eq!(
            together.unregister_selection_sources_in(document, released.iter().copied()),
            removed
        );
        assert_same_selection(&together, &separate);
        if selected_before {
            match together.source_selection() {
                Some(_) => kept += 1,
                None => lost += 1,
            }
        }
        for app in [&mut together, &mut separate] {
            app.build_frame().unwrap();
        }
        assert_same_selection(&together, &separate);
        for app in [&mut together, &mut separate] {
            app.register_selection_sources_in(
                document,
                released
                    .iter()
                    .filter(|id| id.0 < SOURCES as u64)
                    .map(|id| two_line_source(id.0)),
            )
            .unwrap();
            app.build_frame().unwrap();
        }
        assert_same_selection(&together, &separate);
    }
    assert!(lost > 10 && kept > 10, "lost {lost}, kept {kept}");
}

#[test]
fn releasing_many_sources_orders_and_paints_as_often_as_releasing_one() {
    let work_of_releasing = |count: u64| {
        let mut app = two_document_page(200);
        app.build_frame().unwrap();
        let document = SelectionDocumentId(1);
        let released = (0..count).map(SelectionSourceId);
        assert_eq!(
            app.unregister_selection_sources_in(document, released),
            count as usize
        );
        app.build_frame().unwrap();
        let work = app.frame_work();
        (work.selection_order_updates, work.selection_paints)
    };
    let one = work_of_releasing(1);
    assert_eq!(one.0, 1);
    assert_eq!(work_of_releasing(150), one);
    assert_eq!(work_of_releasing(200), one);
}

#[test]
fn source_selection_reports_its_ends_in_reading_order_only_while_it_is_what_copy_uses() {
    let mut app = two_document_page(4);
    assert_eq!(app.source_selection(), None);
    let (first, last) = (Point::new(0.0, 10.0), Point::new(290.0, 110.0));
    let expected = SourceSelection {
        document: SelectionDocumentId(1),
        start: SourcePosition {
            source: SelectionSourceId(0),
            offset: 0,
        },
        end: SourcePosition {
            source: SelectionSourceId(2),
            offset: 17,
        },
    };
    drag(&mut app, first, last, 1.0);
    let selected = app.selected_text();
    assert_eq!(app.source_selection(), Some(expected));
    drag(&mut app, last, first, 3.0);
    assert_eq!(app.selected_text(), selected);
    assert_eq!(app.source_selection(), Some(expected));
    app.unregister_selection_sources_in(SelectionDocumentId(1), [SelectionSourceId(2)]);
    assert_eq!(app.source_selection(), None);
}

#[test]
fn rows_mounted_in_one_frame_order_their_sources_once_and_remounted_rows_not_at_all() {
    use aqua_ui::collection::{List, PreparedCollectionRow};

    let mut app = Runtime::new(SharedFonts::new(), SharedRuns::new());
    app.mount(|_| {
        List::new()
            .items(0..1000u64)
            .key(|index| *index)
            .try_row(|index| {
                Ok(PreparedCollectionRow {
                    element: Text::builder()
                        .arg(format!("row {index}"))
                        .style(Style::new().height(px(20.0)))
                        .build(),
                    selection_sources: vec![(SelectionDocumentId(1), two_line_source(*index))],
                })
            })
            .virtualize()
            .build()
    })
    .unwrap();
    app.set_viewport(200.0, 400.0, 1.0);
    app.build_frame().unwrap();
    let root = app.tree().root().unwrap();
    let mut updates_at = |offset: f32| {
        assert!(app.tree_mut().scroll_to(root, Point::new(0.0, offset)));
        app.build_frame().unwrap();
        app.frame_work().selection_order_updates
    };
    assert_eq!(updates_at(10000.0), 1);
    assert_eq!(updates_at(0.0), 0);
}

#[test]
fn a_batch_released_in_bulk_registers_again_and_its_sources_can_change_owner() {
    use aqua_ui::collection::{
        BatchedCollectionRow, List, SelectionBatchOwner, SelectionSourceBatch,
    };
    use std::cell::RefCell;
    use std::rc::Rc;

    let document = SelectionDocumentId(31);
    let batch = |owner, revision, ids: std::ops::Range<u64>| {
        Arc::new(SelectionSourceBatch::new(
            document,
            owner,
            revision,
            ids.map(two_line_source).collect(),
        ))
    };
    let (first, second) = (SelectionBatchOwner::new(), SelectionBatchOwner::new());
    let batches = Rc::new(RefCell::new(vec![batch(first, 1, 0..20)]));
    let row_batches = Rc::clone(&batches);
    let mut app = Runtime::new(SharedFonts::new(), SharedRuns::new());
    app.mount(move |_| {
        List::new()
            .items(0..4000usize)
            .key(|index| *index)
            .try_batched_row(move |index| {
                Ok(BatchedCollectionRow {
                    element: Text::builder().arg(format!("row-{index}")).build(),
                    batches: row_batches.borrow().clone(),
                })
            })
            .virtualize()
            .build()
    })
    .unwrap();
    app.set_viewport(200.0, 100.0, 1.0);
    app.build_frame().unwrap();
    let root = app.tree().root().unwrap();
    let mut offset = 0.0;
    let mut mount_rows = |app: &mut Runtime| {
        offset += 5000.0;
        assert!(app.tree_mut().scroll_to(root, Point::new(0.0, offset)));
        app.build_frame().is_ok()
    };
    let release = |app: &mut Runtime, ids: std::ops::Range<u64>| {
        app.unregister_selection_sources_in(document, ids.map(SelectionSourceId))
    };

    assert_eq!(release(&mut app, 0..15), 15);
    assert!(mount_rows(&mut app));
    assert_eq!(release(&mut app, 0..15), 15);
    assert!(mount_rows(&mut app));

    *batches.borrow_mut() = vec![batch(second, 1, 10..30)];
    assert!(!mount_rows(&mut app));
    *batches.borrow_mut() = vec![batch(first, 2, 0..10), batch(second, 1, 10..30)];
    assert!(mount_rows(&mut app));
    *batches.borrow_mut() = vec![batch(first, 3, 5..15)];
    assert!(!mount_rows(&mut app));
    app.release_selection_batch_owner(document, second);
    assert!(mount_rows(&mut app));
    assert_eq!(release(&mut app, 0..30), 30);
}

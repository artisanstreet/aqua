use std::cell::{Cell, RefCell};
use std::rc::Rc;

use aqua_core::{NodeId, Point, Size};
use aqua_reactive::Runtime;
use aqua_ui::binding::View;
use aqua_ui::collection::{
    AnchorEdge, Change, CollectionAnchor, CollectionDescriptor, CollectionError, CollectionLayout,
    CollectionRevealAlignment, CollectionRole, CollectionSnapshot, CollectionSource, ColumnBuilder,
    FollowMode, FollowState, List, SnapshotLineage, Table,
};
use aqua_ui::element::{ui, Element, Key};
use aqua_ui::layout::NaiveMeasurer;
use aqua_ui::style::{Length, Style};
use aqua_ui::tree::UiTree;
use aqua_ui::JustifyContent;

struct Screen {
    tree: UiTree,
    view: View,
    _runtime: Runtime,
    size: Size,
}

impl Screen {
    fn new(size: Size) -> Self {
        let tree = UiTree::new();
        let runtime = Runtime::new();
        let view = View::new(runtime.create_scope(), tree.command_sink());
        Self {
            tree,
            view,
            _runtime: runtime,
            size,
        }
    }

    fn show(&mut self, element: Element) -> NodeId {
        self.view
            .set_content(&mut self.tree, vec![element])
            .unwrap()[0]
    }

    fn drive(&mut self) {
        self.view
            .compute_layout(&mut self.tree, self.size, &NaiveMeasurer)
            .unwrap();
    }

    fn screen_top(&self, row: u64) -> f32 {
        let node = self
            .tree
            .find_by_key(row)
            .unwrap_or_else(|| panic!("row {row} is mounted"));
        self.tree.visual_rect(node).unwrap().y
    }

    fn screen_bottom(&self, row: u64) -> f32 {
        self.tree
            .visual_rect(self.tree.find_by_key(row).unwrap())
            .unwrap()
            .bottom()
    }
}

fn height_of(row: u64) -> f32 {
    24.0 + (row % 5) as f32 * 31.0
}

fn list(rows: impl IntoIterator<Item = u64>, estimate: f32) -> List<u64> {
    List::new()
        .items(rows)
        .row_key(|row| *row)
        .revision(|row| Some(*row))
        .row(|row| ui::Container::builder().height(height_of(*row)).build())
        .estimated_row_height(Length::Px(estimate))
        .virtualize()
}

fn filling() -> Style {
    Style::new()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
}

#[test]
fn a_padded_list_opens_and_scrolls_to_its_real_ends() {
    let mut screen = Screen::new(Size::new(300.0, 400.0));
    let root = screen.show(
        list(0..500, 9.0)
            .style(filling().padding(Length::Px(16.0)).gap(5.0))
            .build(),
    );
    screen
        .view
        .set_collection_follow_mode(&mut screen.tree, root, FollowMode::Tail);
    screen.drive();
    let settled = screen.screen_bottom(499);
    assert_eq!(settled, 400.0);
    screen.drive();
    assert_eq!(screen.screen_bottom(499), settled);
    assert_eq!(
        screen.view.collection_follow_state(root),
        Some(FollowState::Tail { is_following: true })
    );
    screen.tree.scroll_to(root, Point::ZERO);
    screen.drive();
    assert_eq!(screen.screen_top(0), 16.0);
}

#[test]
fn revealing_an_unmeasured_row_aligns_its_real_edge() {
    for estimate in [4.0, 400.0] {
        for (alignment, row) in [
            (CollectionRevealAlignment::Start, 333),
            (CollectionRevealAlignment::End, 333),
            (CollectionRevealAlignment::Nearest, 333),
        ] {
            let mut screen = Screen::new(Size::new(300.0, 400.0));
            let root = screen.show(list(0..500, estimate).style(filling()).build());
            screen.drive();
            assert!(screen.view.reveal_collection_index_aligned(
                &mut screen.tree,
                root,
                row,
                alignment
            ));
            screen.drive();
            let row = row as u64;
            match alignment {
                CollectionRevealAlignment::Start => assert_eq!(screen.screen_top(row), 0.0),
                CollectionRevealAlignment::End | CollectionRevealAlignment::Nearest => {
                    assert_eq!(screen.screen_bottom(row), 400.0);
                }
            }
        }
    }
}

#[test]
fn a_row_taller_than_the_viewport_is_revealed_from_its_start() {
    let mut screen = Screen::new(Size::new(300.0, 400.0));
    let rows = List::new()
        .items(0..100u64)
        .row_key(|row| *row)
        .revision(|row| Some(*row))
        .row(|row| {
            let height = if *row == 60 { 1_500.0 } else { 50.0 };
            ui::Container::builder().height(height).build()
        })
        .estimated_row_height(Length::Px(50.0))
        .style(filling())
        .virtualize()
        .build();
    let root = screen.show(rows);
    screen.drive();
    assert!(screen
        .view
        .reveal_collection_index(&mut screen.tree, root, 60));
    screen.drive();
    assert_eq!(screen.screen_top(60), 0.0);
}

#[test]
fn resizing_the_window_keeps_following_the_tail() {
    let mut screen = Screen::new(Size::new(300.0, 400.0));
    let root = screen.show(list(0..200, 60.0).style(filling()).build());
    screen
        .view
        .set_collection_follow_mode(&mut screen.tree, root, FollowMode::Tail);
    screen.drive();
    for height in [700.0, 250.0, 900.0] {
        screen.size = Size::new(300.0, height);
        screen.drive();
        assert_eq!(screen.screen_bottom(199), height);
        assert_eq!(
            screen.view.collection_follow_state(root),
            Some(FollowState::Tail { is_following: true })
        );
    }
}

#[test]
fn a_short_list_rests_at_its_aligned_end_until_it_overflows() {
    let mut screen = Screen::new(Size::new(300.0, 400.0));
    let aligned = |count: u64| {
        list(0..count, 300.0)
            .style(filling().justify(JustifyContent::SAFE_END))
            .build()
    };
    let root = screen.show(aligned(3));
    screen
        .view
        .set_collection_follow_mode(&mut screen.tree, root, FollowMode::Tail);
    screen.drive();
    assert_eq!(screen.screen_bottom(2), 400.0);
    screen.show(aligned(40));
    screen.drive();
    assert_eq!(screen.screen_bottom(39), 400.0);
    screen.show(aligned(2));
    screen.drive();
    assert_eq!(screen.screen_bottom(1), 400.0);
}

#[test]
fn a_nested_list_settles_the_row_that_holds_it_within_the_frame() {
    let mut screen = Screen::new(Size::new(300.0, 400.0));
    let rows = List::new()
        .items(0..80u64)
        .row_key(|row| *row)
        .revision(|row| Some(*row))
        .row(|row| {
            let inner = 1_000 * (*row + 1);
            List::new()
                .items((0..3).map(|nested| inner + nested))
                .row_key(|nested| *nested)
                .revision(|nested| Some(*nested))
                .row(|_| ui::Container::builder().height(25.0).build())
                .build()
        })
        .estimated_row_height(Length::Px(500.0))
        .style(filling())
        .virtualize()
        .build();
    let root = screen.show(rows);
    screen.view.set_collection_anchor(
        &mut screen.tree,
        root,
        CollectionAnchor {
            row: 40,
            edge: AnchorEdge::Start,
            offset: 0.0,
        },
    );
    screen.drive();
    assert_eq!(screen.screen_top(40), 0.0);
    assert_eq!(screen.screen_top(43), 225.0);
    assert_eq!(screen.screen_top(45_002), 350.0);
    screen.drive();
    assert_eq!(screen.screen_top(45_002), 350.0);
}

#[test]
fn a_table_applies_changes_and_keeps_its_reader_in_place() {
    let built = Rc::new(RefCell::new(Vec::new()));
    let lineage = SnapshotLineage::new();
    let table = |rows: Vec<(u64, u64)>, number: u64, changes: Option<Vec<Change>>| {
        let cells = Rc::clone(&built);
        let table = Table::new()
            .shared_items(Rc::new(rows))
            .row_key(|(row, _)| *row)
            .revision(|(_, version)| Some(*version))
            .snapshot(lineage.at(number))
            .columns([ColumnBuilder::new("name")
                .header(|| ui::Container::builder().height(20.0).build())
                .cell(move |(row, _): &(u64, u64)| {
                    cells.borrow_mut().push(*row);
                    ui::Container::builder().height(height_of(*row)).build()
                })
                .width(Length::Px(200.0))
                .build()])
            .estimated_row_height(Length::Px(10.0))
            .style(filling())
            .virtualize();
        match changes {
            Some(changes) => table.changed_since(number - 1, changes),
            None => table,
        }
        .build()
    };
    let mut rows: Vec<(u64, u64)> = (0..2_000).map(|row| (row, 0)).collect();
    let mut screen = Screen::new(Size::new(300.0, 400.0));
    let root = screen.show(table(rows.clone(), 1, None));
    let reading = CollectionAnchor {
        row: 900,
        edge: AnchorEdge::Start,
        offset: 0.0,
    };
    screen
        .view
        .set_collection_anchor(&mut screen.tree, root, reading);
    screen.drive();
    let top = screen.screen_top(900);
    let work = screen.view.collection_work(root).unwrap();
    built.borrow_mut().clear();

    rows.splice(10..12, [(5_000, 0), (5_001, 0), (5_002, 0)]);
    let changed = rows.iter().position(|(row, _)| *row == 901).unwrap();
    rows[changed].1 = 1;
    screen.show(table(
        rows,
        2,
        Some(vec![
            Change::Splice {
                at: 10,
                removed: 2,
                inserted: 3,
            },
            Change::Update {
                rows: changed..changed + 1,
            },
        ]),
    ));
    screen.drive();
    assert_eq!(screen.screen_top(900), top);
    assert_eq!(*built.borrow(), [901]);
    let after = screen.view.collection_work(root).unwrap();
    assert!(after.keys_read - work.keys_read < 20);
    assert!(after.heights_written - work.heights_written < 20);
}

struct Indexed {
    len: usize,
    read: Rc<Cell<usize>>,
    snapshot: Option<CollectionSnapshot>,
    height: fn(u64) -> f32,
}

impl CollectionSource for Indexed {
    fn len(&self) -> usize {
        self.len
    }
    fn stable_indexed(&self) -> bool {
        true
    }
    fn key(&self, index: usize) -> Key {
        Key::U64(self.row_key(index))
    }
    fn row_key(&self, index: usize) -> u64 {
        self.read.set(self.read.get() + 1);
        index as u64
    }
    fn row_revision(&self, index: usize) -> Option<u64> {
        Some(index as u64)
    }
    fn snapshot(&self) -> Option<CollectionSnapshot> {
        self.snapshot
    }
    fn layout(&self, width: f32) -> CollectionLayout {
        CollectionLayout {
            content_width: width,
            column_widths: Vec::new(),
        }
    }
    fn row(&self, index: usize, _: &CollectionLayout) -> Element {
        ui::Container::builder()
            .height((self.height)(index as u64))
            .build()
    }
    fn header(&self, _: &CollectionLayout) -> Option<Element> {
        None
    }
    fn role(&self) -> CollectionRole {
        CollectionRole::List
    }
    fn validate(&self) -> Result<(), CollectionError> {
        Ok(())
    }
}

#[test]
fn a_stable_indexed_list_places_real_heights_without_reading_all_keys() {
    let read = Rc::new(Cell::new(0));
    let indexed = |len| {
        Element::collection(CollectionDescriptor::new(
            Rc::new(Indexed {
                len,
                read: Rc::clone(&read),
                snapshot: None,
                height: height_of,
            }),
            vec![filling()],
            true,
            30.0,
            2,
        ))
    };
    let mut screen = Screen::new(Size::new(300.0, 400.0));
    let root = screen.show(indexed(400_000));
    screen.drive();
    let mut row = 250_000;
    screen.view.reveal_collection_index_aligned(
        &mut screen.tree,
        root,
        250_000,
        CollectionRevealAlignment::Start,
    );
    screen.drive();
    assert_eq!(screen.screen_top(row), 0.0);
    for _ in 0..200 {
        let next = row + 1;
        let expected = screen.screen_top(next) - 60.0;
        let y = screen.tree.scroll_offset(root).unwrap().y;
        screen.tree.scroll_to(root, Point::new(0.0, y + 60.0));
        screen.drive();
        assert_eq!(screen.screen_top(next), expected);
        if expected <= 0.0 {
            row = next;
        }
    }
    assert!(read.get() < 60_000, "{}", read.get());
    let top = screen.screen_top(row);
    screen.show(indexed(300_000));
    screen.drive();
    assert_eq!(screen.screen_top(row), top);
    screen.show(indexed(50));
    screen.drive();
    assert_eq!(screen.screen_bottom(49), 400.0);
}

#[test]
fn another_data_set_replaces_the_rows_of_a_stable_indexed_list() {
    let read = Rc::new(Cell::new(0));
    let indexed = |lineage: SnapshotLineage, height| {
        Element::collection(CollectionDescriptor::new(
            Rc::new(Indexed {
                len: 200,
                read: Rc::clone(&read),
                snapshot: Some(lineage.at(1)),
                height,
            }),
            vec![filling()],
            true,
            30.0,
            2,
        ))
    };
    let replacement: fn(u64) -> f32 = |row| 40.0 + (row % 3) as f32 * 10.0;
    let mut screen = Screen::new(Size::new(300.0, 400.0));
    let root = screen.show(indexed(SnapshotLineage::new(), height_of));
    for _ in 0..5 {
        screen.drive();
        let y = screen.tree.scroll_offset(root).unwrap().y;
        screen.tree.scroll_to(root, Point::new(0.0, y + 300.0));
    }
    screen.tree.scroll_to(root, Point::ZERO);
    screen.drive();

    let other = SnapshotLineage::new();
    screen.show(indexed(other, replacement));
    screen.drive();
    let mut fresh = Screen::new(Size::new(300.0, 400.0));
    let fresh_root = fresh.show(indexed(other, replacement));
    fresh.drive();
    for row in 0..8 {
        assert_eq!(screen.screen_top(row), fresh.screen_top(row), "row {row}");
        assert_eq!(screen.screen_bottom(row), fresh.screen_bottom(row));
    }
    assert_eq!(
        screen.tree.content_size(root),
        fresh.tree.content_size(fresh_root)
    );
}

#[test]
fn a_focused_row_survives_a_rebuild_while_scrolled_away() {
    let shown = |version: u64| {
        List::new()
            .items(0..2_000u64)
            .row_key(|row| *row)
            .revision(move |_| Some(version))
            .row(|row| {
                ui::Text::builder()
                    .arg(format!("row-{row}"))
                    .editable(true)
                    .build()
            })
            .estimated_row_height(Length::Px(20.0))
            .style(filling())
            .virtualize()
            .build()
    };
    let mut screen = Screen::new(Size::new(300.0, 400.0));
    let root = screen.show(shown(0));
    screen.drive();
    let row = screen.tree.find_by_key(3).unwrap();
    let field = screen.tree.get(row).unwrap().children[0];
    assert!(screen.tree.set_focused(Some(field)));
    screen.tree.scroll_to(root, Point::new(0.0, 9_000.0));
    screen.drive();
    assert_eq!(screen.tree.focused(), Some(field));
    screen.show(shown(1));
    screen.drive();
    assert_eq!(screen.tree.focused(), Some(field));
    assert_eq!(screen.tree.find_by_key(3), Some(row));
    assert!(screen.tree.get(root).unwrap().children.len() < 60);
}

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use aqua_core::{NodeId, Point, Role, Size};
use aqua_reactive::Runtime;
use aqua_ui::binding::{MountError, View};
use aqua_ui::collection::{
    Change, CollectionAnchor, CollectionDescriptor, CollectionError, CollectionLayout,
    CollectionRole, CollectionRow, CollectionRowRegistration, CollectionSnapshot, CollectionSource,
    CollectionWork, FollowMode, FollowState, HeightIntent, List, RowHeight, RowLease,
    SnapshotLineage,
};
use aqua_ui::element::{ui, Element, Key, LowerError};
use aqua_ui::layout::NaiveMeasurer;
use aqua_ui::style::{Length, Style};
use aqua_ui::tree::UiTree;

const WIDTH: f32 = 400.0;
const HEIGHT: f32 = 600.0;

#[derive(Clone, Copy, PartialEq)]
struct Entry {
    key: u64,
    version: u64,
    height: f32,
}

#[derive(Default)]
struct Counts {
    keys: Cell<usize>,
    built: RefCell<Vec<u64>>,
    leases: RefCell<HashMap<u64, usize>>,
}

struct Lease {
    counts: Rc<Counts>,
    key: u64,
}

impl Drop for Lease {
    fn drop(&mut self) {
        *self.counts.leases.borrow_mut().get_mut(&self.key).unwrap() -= 1;
    }
}

struct Rows {
    entries: Rc<RefCell<Vec<Entry>>>,
    len: usize,
    snapshot: CollectionSnapshot,
    since: Option<(u64, Vec<Change>)>,
    hint: fn(&Entry) -> Option<RowHeight>,
    counts: Rc<Counts>,
}

impl CollectionSource for Rows {
    fn len(&self) -> usize {
        self.len
    }
    fn key(&self, index: usize) -> Key {
        Key::U64(self.row_key(index))
    }
    fn row_key(&self, index: usize) -> u64 {
        self.counts.keys.set(self.counts.keys.get() + 1);
        self.entries.borrow()[index].key
    }
    fn row_revision(&self, index: usize) -> Option<u64> {
        Some(self.entries.borrow()[index].version)
    }
    fn row_height(&self, index: usize) -> Option<RowHeight> {
        (self.hint)(&self.entries.borrow()[index])
    }
    fn snapshot(&self) -> Option<CollectionSnapshot> {
        Some(self.snapshot)
    }
    fn changes_since(&self, revision: u64) -> Option<Vec<Change>> {
        self.since
            .as_ref()
            .filter(|(since, _)| *since == revision)
            .map(|(_, changes)| changes.clone())
    }
    fn layout(&self, available_width: f32) -> CollectionLayout {
        CollectionLayout {
            content_width: available_width,
            column_widths: Vec::new(),
        }
    }
    fn row(&self, index: usize, _: &CollectionLayout) -> Element {
        let entry = self.entries.borrow()[index];
        self.counts.built.borrow_mut().push(entry.key);
        ui::Container::builder()
            .height(entry.height)
            .child(
                ui::Text::builder()
                    .arg(format!("row-{}", entry.key))
                    .build(),
            )
            .build()
            .role(Role::ListItem)
    }
    fn mount_row(
        &self,
        index: usize,
        layout: &CollectionLayout,
    ) -> Result<CollectionRow, CollectionError> {
        let key = self.entries.borrow()[index].key;
        *self.counts.leases.borrow_mut().entry(key).or_default() += 1;
        Ok(CollectionRow {
            element: self.row(index, layout),
            registration: CollectionRowRegistration::default(),
            lease: Some(RowLease::new(Lease {
                counts: Rc::clone(&self.counts),
                key,
            })),
        })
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

struct Harness {
    tree: UiTree,
    view: View,
    _runtime: Runtime,
    entries: Rc<RefCell<Vec<Entry>>>,
    counts: Rc<Counts>,
    hint: fn(&Entry) -> Option<RowHeight>,
    estimate: f32,
    gap: f32,
    padding: f32,
    overscan: f32,
    shape_epoch: Option<u64>,
    lineage: SnapshotLineage,
    revision: u64,
}

impl Harness {
    fn new(entries: Vec<Entry>, estimate: f32) -> Self {
        let tree = UiTree::new();
        let runtime = Runtime::new();
        let view = View::new(runtime.create_scope(), tree.command_sink());
        Self {
            tree,
            view,
            _runtime: runtime,
            entries: Rc::new(RefCell::new(entries)),
            counts: Rc::default(),
            hint: |_| None,
            estimate,
            gap: 0.0,
            padding: 0.0,
            overscan: 200.0,
            shape_epoch: None,
            lineage: SnapshotLineage::new(),
            revision: 0,
        }
    }

    fn show(&mut self, changes: Option<Vec<Change>>) -> Result<Vec<NodeId>, MountError> {
        let previous = self.revision;
        self.revision += 1;
        let source = Rows {
            len: self.entries.borrow().len(),
            entries: Rc::clone(&self.entries),
            snapshot: self.lineage.at(self.revision),
            since: changes.map(|changes| (previous, changes)),
            hint: self.hint,
            counts: Rc::clone(&self.counts),
        };
        let mut descriptor = CollectionDescriptor::new(
            Rc::new(source),
            vec![Style::new()
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0))
                .padding(Length::Px(self.padding))
                .gap(self.gap)],
            true,
            self.estimate,
            0,
        );
        descriptor.overscan_pixels = Some(self.overscan);
        descriptor.shape_epoch = self.shape_epoch;
        self.view.set_content(
            &mut self.tree,
            vec![Element::collection(descriptor).with_key("rows")],
        )
    }

    fn drive(&mut self) {
        self.drive_in(WIDTH, HEIGHT);
    }

    fn drive_in(&mut self, width: f32, height: f32) {
        self.view
            .compute_layout(&mut self.tree, Size::new(width, height), &NaiveMeasurer)
            .unwrap();
    }

    fn root(&self) -> NodeId {
        self.view.root().unwrap()
    }

    fn scroll_by(&mut self, delta: f32) {
        let root = self.root();
        let y = self.tree.scroll_offset(root).unwrap().y;
        self.tree.scroll_to(root, Point::new(0.0, y + delta));
    }

    fn scroll_top(&self) -> f32 {
        self.tree.scroll_offset(self.root()).unwrap().y
    }

    fn work(&self) -> CollectionWork {
        self.view.collection_work(self.root()).unwrap()
    }

    fn placed(&self) -> Vec<(u64, f32, f32)> {
        let root = self.root();
        let origin = self.tree.rect(root).unwrap().y + self.scroll_top();
        self.tree
            .get(root)
            .unwrap()
            .children
            .iter()
            .filter_map(|child| {
                let key = self.tree.get(*child)?.key?;
                let rect = self.tree.rect(*child)?;
                Some((key, rect.y - origin, rect.h))
            })
            .collect()
    }

    fn visible(&self) -> Vec<(u64, f32, f32)> {
        self.placed()
            .into_iter()
            .filter(|(_, top, height)| top + height > 0.0 && *top < HEIGHT)
            .collect()
    }

    fn assert_covered(&self) {
        let visible = self.visible();
        let (_, first, _) = visible.first().expect("rows are visible");
        assert!(*first <= self.gap, "blank space above {visible:?}");
        let (_, last, height) = visible.last().unwrap();
        assert!(
            last + height + self.gap >= HEIGHT,
            "blank space below {visible:?}"
        );
        for pair in visible.windows(2) {
            assert_eq!(pair[0].1 + pair[0].2 + self.gap, pair[1].1, "{visible:?}");
        }
    }
}

fn entries(count: u64, height: impl Fn(u64) -> f32) -> Vec<Entry> {
    (0..count)
        .map(|key| Entry {
            key,
            version: 0,
            height: height(key),
        })
        .collect()
}

fn varied(key: u64) -> f32 {
    20.0 + (key % 7) as f32 * 13.0
}

#[test]
fn appending_or_changing_one_row_of_many_does_a_constant_amount_of_work() {
    let mut harness = Harness::new(entries(20_000, varied), 40.0);
    let root = harness.show(None).unwrap()[0];
    harness
        .view
        .set_collection_follow_mode(&mut harness.tree, root, FollowMode::Tail);
    harness.drive();
    harness.drive();

    let before = harness.work();
    harness.entries.borrow_mut().push(Entry {
        key: 20_000,
        version: 0,
        height: 90.0,
    });
    harness.counts.keys.set(0);
    harness
        .show(Some(vec![Change::Splice {
            at: 20_000,
            removed: 0,
            inserted: 1,
        }]))
        .unwrap();
    harness.drive();
    let appended = harness.work();
    assert!(
        harness.counts.keys.get() < 100,
        "{}",
        harness.counts.keys.get()
    );
    assert!(appended.keys_read - before.keys_read < 100);
    assert!(appended.heights_written - before.heights_written < 100);
    assert_eq!(appended.rows_built - before.rows_built, 1);
    assert_eq!(harness.visible().last().unwrap(), &(20_000, 510.0, 90.0));

    harness.entries.borrow_mut()[20_000] = Entry {
        key: 20_000,
        version: 1,
        height: 130.0,
    };
    harness.counts.keys.set(0);
    harness.counts.built.borrow_mut().clear();
    harness
        .show(Some(vec![Change::Update {
            rows: 20_000..20_001,
        }]))
        .unwrap();
    harness.drive();
    let changed = harness.work();
    assert!(harness.counts.keys.get() < 100);
    assert!(changed.heights_written - appended.heights_written < 100);
    assert_eq!(*harness.counts.built.borrow(), [20_000]);
    assert_eq!(harness.visible().last().unwrap(), &(20_000, 470.0, 130.0));

    harness.entries.borrow_mut()[5].height = 500.0;
    harness.entries.borrow_mut()[5].version = 1;
    harness
        .show(Some(vec![Change::Update { rows: 5..6 }]))
        .unwrap();
    harness.drive();
    assert_eq!(harness.work().rows_built, changed.rows_built);
}

#[test]
fn a_refresh_without_changes_derives_the_splice_from_the_keys() {
    let mut harness = Harness::new(entries(5_000, varied), 40.0);
    harness.show(None).unwrap();
    harness.drive();
    let before = harness.work();
    harness.counts.built.borrow_mut().clear();
    let inserted = Entry {
        key: 9_000,
        version: 0,
        height: 50.0,
    };
    harness.entries.borrow_mut().insert(2_500, inserted);
    harness.show(None).unwrap();
    harness.drive();
    let after = harness.work();
    assert!(after.heights_written - before.heights_written < 20);
    assert!(harness.counts.built.borrow().is_empty());
}

#[test]
fn opening_at_the_tail_is_exact_on_the_first_frame_with_wrong_estimates() {
    for estimate in [5.0, 500.0] {
        let mut harness = Harness::new(entries(3_000, varied), estimate);
        harness.gap = 6.0;
        let root = harness.show(None).unwrap()[0];
        harness
            .view
            .set_collection_follow_mode(&mut harness.tree, root, FollowMode::Tail);
        harness.drive();
        harness.assert_covered();
        let first = harness.placed();
        let (last, top, height) = *first.last().unwrap();
        assert_eq!((last, top + height), (2_999, HEIGHT));
        let passes = harness.tree.layout_work().passes;
        assert!(passes <= 2, "{passes} layouts for the first frame");
        let work = harness.work();
        assert_eq!(work.rows_built, work.rows_measured);
        assert!(work.rows_built < 40, "{work:?}");
        for _ in 0..3 {
            harness.drive();
            assert_eq!(harness.placed(), first);
        }
        assert_eq!(harness.work(), work);
        assert_eq!(harness.tree.layout_work().passes, passes);
    }
}

#[test]
fn opening_at_an_anchor_places_that_row_exactly() {
    for estimate in [5.0, 500.0] {
        let mut harness = Harness::new(entries(3_000, varied), estimate);
        let root = harness.show(None).unwrap()[0];
        let anchor = CollectionAnchor {
            row: 1_700,
            edge: aqua_ui::collection::AnchorEdge::Start,
            offset: 7.0,
        };
        assert!(harness
            .view
            .set_collection_anchor(&mut harness.tree, root, anchor));
        harness.drive();
        harness.assert_covered();
        assert_eq!(harness.visible()[0], (1_700, -7.0, varied(1_700)));
        assert_eq!(harness.view.collection_anchor(root), Some(anchor));
        assert!(harness.work().rows_built < 40);
    }
}

#[test]
fn a_short_scroll_builds_only_the_rows_it_brings_in() {
    let mut harness = Harness::new(entries(2_000, varied), 60.0);
    harness.show(None).unwrap();
    harness.drive();
    for _ in 0..40 {
        let resident: Vec<u64> = harness.placed().iter().map(|(key, ..)| *key).collect();
        let nodes = harness.tree.get(harness.root()).unwrap().children.clone();
        harness.counts.built.borrow_mut().clear();
        let passes = harness.tree.layout_work().passes;
        harness.scroll_by(80.0);
        harness.drive();
        harness.assert_covered();
        let now: Vec<u64> = harness.placed().iter().map(|(key, ..)| *key).collect();
        let mut entered: Vec<u64> = now
            .iter()
            .copied()
            .filter(|key| !resident.contains(key))
            .collect();
        let mut built = harness.counts.built.borrow().clone();
        entered.sort_unstable();
        built.sort_unstable();
        assert_eq!(built, entered);
        assert!(harness.tree.layout_work().passes - passes <= 1);
        let kept = harness
            .tree
            .get(harness.root())
            .unwrap()
            .children
            .iter()
            .filter(|node| nodes.contains(node))
            .count();
        assert!(kept >= resident.iter().filter(|key| now.contains(key)).count());
    }
    assert!(harness.scroll_top() >= 40.0 * 80.0);
}

#[test]
fn rows_measured_above_the_reader_do_not_move_what_is_visible() {
    let mut harness = Harness::new(entries(2_000, varied), 8.0);
    harness.gap = 3.0;
    let root = harness.show(None).unwrap()[0];
    harness.drive();
    harness.tree.scroll_to(root, Point::new(0.0, 9_000.0));
    harness.drive();
    for _ in 0..120 {
        let before: HashMap<u64, f32> = harness
            .visible()
            .into_iter()
            .map(|(key, top, _)| (key, top))
            .collect();
        harness.scroll_by(-35.0);
        harness.drive();
        harness.assert_covered();
        for (key, top, _) in harness.visible() {
            if let Some(previous) = before.get(&key) {
                assert_eq!(top, previous + 35.0, "row {key}");
            }
        }
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit.max(1) as u64) as usize
    }
}

#[test]
fn random_edits_scrolls_and_widths_match_a_list_built_from_scratch() {
    for seed in 1..=6u64 {
        let mut random = Random(seed * 0x9e37_79b9);
        let mut harness = Harness::new(entries(400, varied), [6.0, 45.0, 400.0][seed as usize % 3]);
        harness.gap = (seed % 2) as f32 * 5.0;
        harness.show(None).unwrap();
        harness.drive();
        let mut next_key = 10_000;
        let mut width = WIDTH;
        for step in 0..150 {
            let before = harness.visible();
            let mut disturbed = Vec::new();
            let mut scrolled = false;
            match random.below(6) {
                0 | 1 => {
                    let mut changes = Vec::new();
                    for _ in 0..=random.below(3) {
                        let mut list = harness.entries.borrow_mut();
                        let at = random.below(list.len() + 1);
                        let removed = random.below(6).min(list.len() - at);
                        let inserted = random.below(6);
                        let fresh: Vec<_> = (0..inserted)
                            .map(|_| {
                                next_key += 1;
                                Entry {
                                    key: next_key,
                                    version: 0,
                                    height: 10.0 + random.below(120) as f32,
                                }
                            })
                            .collect();
                        list.splice(at..at + removed, fresh);
                        changes.push(Change::Splice {
                            at,
                            removed,
                            inserted,
                        });
                    }
                    let described = random.below(3) > 0;
                    harness.show(described.then_some(changes)).unwrap();
                }
                2 => {
                    let mut list = harness.entries.borrow_mut();
                    let start = random.below(list.len());
                    let end = (start + 1 + random.below(4)).min(list.len());
                    for entry in &mut list[start..end] {
                        entry.version += 1;
                        entry.height = 10.0 + random.below(160) as f32;
                        disturbed.push(entry.key);
                    }
                    drop(list);
                    harness
                        .show(Some(vec![Change::Update { rows: start..end }]))
                        .unwrap();
                }
                3 => width = 200.0 + random.below(5) as f32 * 60.0,
                4 => {
                    let mut list = harness.entries.borrow_mut();
                    let from = random.below(list.len());
                    let entry = list.remove(from);
                    let to = random.below(list.len() + 1);
                    list.insert(to, entry);
                    disturbed.push(entry.key);
                    drop(list);
                    harness.show(None).unwrap();
                }
                _ => {
                    let distance = random.below(3_000) as f32 - 1_500.0;
                    harness.scroll_by(distance);
                    scrolled = true;
                }
            }
            harness.drive_in(width, HEIGHT);
            harness.assert_covered();
            let root = harness.root();
            let anchor = harness.view.collection_anchor(root).unwrap();

            let limit = harness.tree.scroll_limit(root).y;
            let free = harness.scroll_top() > 0.0 && harness.scroll_top() < limit;
            if free && !scrolled {
                let remaining: HashMap<u64, f32> = harness
                    .placed()
                    .into_iter()
                    .map(|(key, top, _)| (key, top))
                    .collect();
                let listed: Vec<u64> = harness
                    .entries
                    .borrow()
                    .iter()
                    .map(|entry| entry.key)
                    .collect();
                if let Some((key, top, _)) = before
                    .iter()
                    .find(|(key, ..)| listed.contains(key))
                    .filter(|(key, ..)| !disturbed.contains(key))
                {
                    assert_eq!(remaining.get(key), Some(top), "seed {seed} step {step}");
                }
            }

            let mut fresh = Harness::new(harness.entries.borrow().clone(), 70.0);
            fresh.gap = harness.gap;
            let root = fresh.show(None).unwrap()[0];
            assert!(fresh
                .view
                .set_collection_anchor(&mut fresh.tree, root, anchor));
            fresh.drive_in(width, HEIGHT);
            assert_eq!(
                harness.visible(),
                fresh.visible(),
                "seed {seed} step {step}"
            );
            let mounted: Vec<u64> = harness.placed().iter().map(|(key, ..)| *key).collect();
            let order: Vec<u64> = harness
                .entries
                .borrow()
                .iter()
                .map(|entry| entry.key)
                .filter(|key| mounted.contains(key))
                .collect();
            assert_eq!(mounted, order);
        }
    }
}

#[test]
fn a_frame_without_input_moves_nothing_at_fractional_heights() {
    for seed in (1..=80u64).chain([200, 1_037, 1_999]) {
        let mut random = Random(seed * 0x9e37_79b9);
        let fraction = |random: &mut Random| 0.25 + random.below(600) as f32 * 0.25;
        let heights: Vec<f32> = (0..200).map(|_| fraction(&mut random)).collect();
        let estimate = [0.5, 33.3, 410.75][seed as usize % 3];
        let mut harness = Harness::new(entries(200, |key| heights[key as usize]), estimate);
        harness.overscan = [0.0, 90.5][random.below(2)];
        harness.gap = [0.0, 2.0, 4.5][random.below(3)];
        harness.padding = [0.0, 7.5][random.below(2)];
        harness
            .tree
            .set_layout_pixel_scale([None, Some(1.0), Some(1.5), Some(2.0)][random.below(4)]);
        let root = harness.show(None).unwrap()[0];
        if random.below(3) == 0 {
            harness
                .view
                .set_collection_follow_mode(&mut harness.tree, root, FollowMode::Tail);
        }
        let mut next_key = 10_000;
        let mut width = WIDTH;
        for step in 0..60 {
            let reading = harness
                .view
                .collection_anchor(root)
                .map(|anchor| anchor.row);
            let place = |harness: &Harness| {
                harness.tree.rect(root)?;
                let limit = harness.tree.scroll_limit(root).y;
                let top = harness.scroll_top();
                harness
                    .placed()
                    .into_iter()
                    .find(|(key, ..)| Some(*key) == reading && top > 0.0 && top < limit)
                    .map(|(_, top, _)| top)
            };
            let before = place(&harness);
            let mut disturbed = false;
            match random.below(5) {
                0 => {
                    let mut list = harness.entries.borrow_mut();
                    let at = random.below(list.len() + 1);
                    let removed = random.below(4).min(list.len() - at);
                    let inserted = random.below(5);
                    let fresh: Vec<_> = (0..inserted)
                        .map(|_| {
                            next_key += 1;
                            Entry {
                                key: next_key,
                                version: 0,
                                height: fraction(&mut random),
                            }
                        })
                        .collect();
                    list.splice(at..at + removed, fresh);
                    drop(list);
                    harness
                        .show(Some(vec![Change::Splice {
                            at,
                            removed,
                            inserted,
                        }]))
                        .unwrap();
                }
                1 => {
                    let row = random.below(harness.entries.borrow().len());
                    let mut entry = harness.entries.borrow()[row];
                    entry.version += 1;
                    entry.height = fraction(&mut random);
                    disturbed = Some(entry.key) == reading;
                    harness.entries.borrow_mut()[row] = entry;
                    harness
                        .show(Some(vec![Change::Update { rows: row..row + 1 }]))
                        .unwrap();
                }
                2 => width = 200.0 + random.below(5) as f32 * 60.5,
                _ => {
                    harness.scroll_by(random.below(1_600) as f32 * 0.5 - 400.0);
                    disturbed = true;
                }
            }
            harness.drive_in(width, HEIGHT);
            if let (Some(before), Some(after), false) = (before, place(&harness), disturbed) {
                assert!(
                    (after - before).abs() <= 0.5,
                    "seed {seed} step {step}: row {reading:?} moved from {before} to {after}"
                );
            }
            let settled = (harness.placed(), harness.scroll_top());
            let work = (harness.work(), harness.tree.layout_work().passes);
            for _ in 0..2 {
                harness.drive_in(width, HEIGHT);
                assert_eq!(
                    (harness.placed(), harness.scroll_top()),
                    settled,
                    "seed {seed} step {step}"
                );
            }
            assert_eq!(
                (harness.work(), harness.tree.layout_work().passes),
                work,
                "seed {seed} step {step}"
            );
        }
    }
}

#[test]
fn wrapped_text_is_measured_once_per_width_and_keeps_the_reader_in_place() {
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let built = Rc::new(Cell::new(0));
    let builds = Rc::clone(&built);
    let list = List::new()
        .items(0..1_000u64)
        .row_key(|key| *key)
        .revision(|key| Some(*key))
        .row(move |key| {
            builds.set(builds.get() + 1);
            ui::Text::builder()
                .arg("word ".repeat(5 + (*key as usize * 37) % 90))
                .wrap(true)
                .build()
        })
        .style(
            Style::new()
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0)),
        )
        .estimated_row_height(Length::Px(15.0))
        .virtualize()
        .build();
    let root = view.set_content(&mut tree, vec![list]).unwrap()[0];
    view.set_collection_anchor(
        &mut tree,
        root,
        CollectionAnchor {
            row: 500,
            edge: aqua_ui::collection::AnchorEdge::Start,
            offset: 0.0,
        },
    );
    let mut heights = Vec::new();
    for width in [400.0, 250.0, 700.0] {
        view.compute_layout(&mut tree, Size::new(width, HEIGHT), &NaiveMeasurer)
            .unwrap();
        let top = tree.scroll_offset(root).unwrap().y;
        let node = tree.find_by_key(500).unwrap();
        assert_eq!(tree.rect(node).unwrap().y, top, "width {width}");
        heights.push(tree.rect(node).unwrap().h);
        let mounted = tree.get(root).unwrap().children.len();
        assert!(
            built.get() < 200 && mounted < 60,
            "{} {mounted}",
            built.get()
        );
    }
    assert!(
        heights[1] > heights[0] && heights[0] > heights[2],
        "{heights:?}"
    );
}

#[test]
fn a_row_lease_lives_exactly_as_long_as_its_row_is_mounted() {
    let mut harness = Harness::new(entries(500, |_| 50.0), 50.0);
    harness.show(None).unwrap();
    harness.drive();
    let held = |harness: &Harness| {
        let mut held: Vec<u64> = harness
            .counts
            .leases
            .borrow()
            .iter()
            .filter(|(_, count)| **count > 0)
            .map(|(key, count)| {
                assert_eq!(*count, 1, "row {key}");
                *key
            })
            .collect();
        held.sort_unstable();
        held
    };
    let mounted = |harness: &Harness| {
        let mut keys: Vec<u64> = harness.placed().iter().map(|(key, ..)| *key).collect();
        keys.sort_unstable();
        keys
    };
    assert_eq!(held(&harness), mounted(&harness));
    for _ in 0..10 {
        harness.scroll_by(730.0);
        harness.drive();
        assert_eq!(held(&harness), mounted(&harness));
    }
    let first = harness.visible()[1].0 as usize;
    harness.entries.borrow_mut()[first].version = 1;
    let removed = harness.entries.borrow_mut().remove(first + 1);
    harness
        .show(Some(vec![
            Change::Update {
                rows: first..first + 1,
            },
            Change::Splice {
                at: first + 1,
                removed: 1,
                inserted: 0,
            },
        ]))
        .unwrap();
    harness.drive();
    assert_eq!(held(&harness), mounted(&harness));
    assert!(!held(&harness).contains(&removed.key));
    let counts = Rc::clone(&harness.counts);
    drop(harness);
    assert!(counts.leases.borrow().values().all(|count| *count == 0));
}

#[test]
fn a_height_intent_moves_the_rows_below_without_rebuilding_any() {
    let mut harness = Harness::new(entries(200, |_| 60.0), 60.0);
    harness.gap = 10.0;
    let root = harness.show(None).unwrap()[0];
    harness.drive();
    harness.counts.built.borrow_mut().clear();
    harness.counts.keys.set(0);
    let tops = |harness: &Harness| {
        let root = harness.root();
        [3, 4].map(|key| {
            let node = harness.tree.find_by_key(key).unwrap();
            harness.tree.rect(node).unwrap().y - harness.tree.rect(root).unwrap().y
        })
    };
    let node = harness.tree.find_by_key(3).unwrap();
    assert_eq!(tops(&harness), [210.0, 280.0]);
    for (fraction, below) in [(0.5, 245.0), (0.1, 217.0), (0.0, 210.0), (0.75, 262.5)] {
        assert!(harness.view.set_collection_row_height(
            &mut harness.tree,
            root,
            3,
            HeightIntent::Fraction(fraction)
        ));
        harness.drive();
        let [row, next] = tops(&harness);
        assert_eq!(row, 210.0);
        assert!((next - below).abs() <= 0.5, "{fraction}: {next}");
        assert_eq!(harness.tree.find_by_key(3), Some(node));
        assert_eq!(harness.tree.rect(node).unwrap().h, 60.0);
    }
    assert!(!harness.counts.built.borrow().contains(&3));
    assert_eq!(harness.counts.keys.get(), 0);

    harness.scroll_by(1_000.0);
    harness.drive();
    let reading = harness.visible();
    assert!(harness.view.set_collection_row_height(
        &mut harness.tree,
        root,
        3,
        HeightIntent::Fraction(0.0)
    ));
    harness.drive();
    assert_eq!(harness.visible(), reading);
    let collapsed = harness.tree.content_size(root).unwrap().h;

    harness.entries.borrow_mut().remove(3);
    harness
        .show(Some(vec![Change::Splice {
            at: 3,
            removed: 1,
            inserted: 0,
        }]))
        .unwrap();
    harness.drive();
    assert_eq!(harness.visible(), reading);
    assert_eq!(harness.tree.content_size(root).unwrap().h, collapsed);
    assert!(!harness.view.set_collection_row_height(
        &mut harness.tree,
        root,
        3,
        HeightIntent::Natural
    ));
}

#[test]
fn an_opened_row_returns_to_its_own_place_in_the_list() {
    let mut harness = Harness::new(entries(50, |_| 60.0), 60.0);
    let root = harness.show(None).unwrap()[0];
    harness.drive();
    let natural = harness.visible();
    for intent in [HeightIntent::Fraction(0.3), HeightIntent::Natural] {
        assert!(harness
            .view
            .set_collection_row_height(&mut harness.tree, root, 2, intent));
        harness.drive();
    }
    assert_eq!(harness.visible(), natural);
}

#[test]
fn supplied_heights_size_the_unmounted_rows() {
    let mut harness = Harness::new(entries(1_000, varied), 10.0);
    harness.hint = |entry| Some(RowHeight::Remembered(entry.height));
    let root = harness.show(None).unwrap()[0];
    harness.drive();
    let total: f32 = harness.entries.borrow().iter().map(|row| row.height).sum();
    assert_eq!(harness.tree.content_size(root).unwrap().h, total);
    harness.entries.borrow_mut()[900].height = 1_000.0;
    harness.entries.borrow_mut()[900].version = 1;
    harness
        .show(Some(vec![Change::Update { rows: 900..901 }]))
        .unwrap();
    harness.drive();
    assert_eq!(
        harness.tree.content_size(root).unwrap().h,
        total - varied(900) + 1_000.0
    );
}

#[test]
fn supplied_heights_arrive_through_a_change_list_with_a_constant_shape_epoch() {
    let mut harness = Harness::new(entries(1_000, varied), 10.0);
    harness.hint = |entry| Some(RowHeight::Remembered(entry.height));
    harness.shape_epoch = Some(7);
    let root = harness.show(None).unwrap()[0];
    harness.drive();
    let total = harness.tree.content_size(root).unwrap().h;
    harness.entries.borrow_mut()[900].height = 1_000.0;
    harness.entries.borrow_mut()[900].version = 1;
    harness.counts.keys.set(0);
    harness
        .show(Some(vec![Change::Update { rows: 900..901 }]))
        .unwrap();
    harness.drive();
    assert_eq!(
        harness.tree.content_size(root).unwrap().h,
        total - varied(900) + 1_000.0
    );
    assert!(harness.counts.keys.get() < 100);
}

#[test]
fn heights_supplied_after_a_lost_change_list_replace_the_known_ones() {
    let mut harness = Harness::new(entries(1_000, varied), 10.0);
    harness.hint = |entry| Some(RowHeight::Remembered(entry.height));
    let root = harness.show(None).unwrap()[0];
    harness.drive();
    harness.scroll_by(20_000.0);
    harness.drive();
    let reading = harness.visible();
    for row in [2, 900] {
        let mut entries = harness.entries.borrow_mut();
        entries[row].height = 1_000.0;
        entries[row].version = 1;
    }
    harness.show(None).unwrap();
    harness.drive();
    let total: f32 = harness.entries.borrow().iter().map(|row| row.height).sum();
    assert_eq!(harness.tree.content_size(root).unwrap().h, total);
    assert_eq!(harness.visible(), reading);
}

#[test]
fn a_row_replaced_under_its_own_key_takes_the_height_supplied_with_it() {
    let mut harness = Harness::new(entries(1_000, varied), 10.0);
    harness.hint = |entry| Some(RowHeight::Remembered(entry.height));
    let root = harness.show(None).unwrap()[0];
    harness.drive();
    harness.scroll_by(20_000.0);
    harness.drive();
    for at in [2, 900] {
        let mut entries = harness.entries.borrow_mut();
        entries[at].height = 1_000.0;
        entries[at].version = 1;
    }
    let replaced = |at| Change::Splice {
        at,
        removed: 1,
        inserted: 1,
    };
    harness
        .show(Some(vec![replaced(2), replaced(900)]))
        .unwrap();
    harness.drive();
    let total: f32 = harness.entries.borrow().iter().map(|row| row.height).sum();
    assert_eq!(harness.tree.content_size(root).unwrap().h, total);
}

#[test]
fn rows_of_another_data_set_do_not_inherit_a_height_animation() {
    let mut harness = Harness::new(entries(100, |_| 60.0), 60.0);
    let root = harness.show(None).unwrap()[0];
    harness.drive();
    let natural = harness.visible();
    for row in [3, 90] {
        assert!(harness.view.set_collection_row_height(
            &mut harness.tree,
            root,
            row,
            HeightIntent::Fraction(0.0)
        ));
    }
    harness.show(None).unwrap();
    harness.drive();
    assert_eq!(harness.tree.content_size(root).unwrap().h, 98.0 * 60.0);
    harness.lineage = SnapshotLineage::new();
    harness.show(None).unwrap();
    harness.drive();
    assert_eq!(harness.visible(), natural);
    assert_eq!(harness.tree.content_size(root).unwrap().h, 100.0 * 60.0);
}

#[test]
fn another_data_set_with_the_same_revision_replaces_the_rows() {
    for (first, count) in [(2_000, 20), (2_000, 35), (0, 20)] {
        let mut harness = Harness::new(entries(20, varied), 40.0);
        harness.hint = |entry| Some(RowHeight::Remembered(entry.height));
        harness.show(None).unwrap();
        harness.drive();
        let revision = harness.revision;
        let other: Vec<Entry> = entries(count, |_| 60.0)
            .into_iter()
            .map(|entry| Entry {
                key: first + entry.key,
                ..entry
            })
            .collect();
        *harness.entries.borrow_mut() = other;
        harness.lineage = SnapshotLineage::new();
        harness.revision = revision - 1;
        harness.show(None).unwrap();
        harness.drive();
        let expected: Vec<_> = (0..10)
            .map(|row| (first + row, row as f32 * 60.0, 60.0))
            .collect();
        assert_eq!(harness.visible(), expected);
        assert_eq!(
            harness.tree.content_size(harness.root()).unwrap().h,
            count as f32 * 60.0
        );
    }
}

#[test]
fn changes_since_a_revision_of_another_data_set_are_not_applied() {
    let mut harness = Harness::new(entries(20, varied), 40.0);
    harness.show(None).unwrap();
    harness.drive();
    *harness.entries.borrow_mut() = entries(21, |_| 60.0)
        .into_iter()
        .map(|entry| Entry {
            key: 2_000 + entry.key,
            ..entry
        })
        .collect();
    harness.lineage = SnapshotLineage::new();
    harness
        .show(Some(vec![Change::Splice {
            at: 20,
            removed: 0,
            inserted: 1,
        }]))
        .unwrap();
    harness.drive();
    let visible: Vec<u64> = harness.visible().iter().map(|(key, ..)| *key).collect();
    assert_eq!(visible, (2_000..2_010).collect::<Vec<_>>());
}

#[test]
fn inconsistent_changes_fail_and_leave_the_list_usable() {
    let mut harness = Harness::new(entries(100, varied), 40.0);
    harness.show(None).unwrap();
    harness.drive();
    let shown = harness.placed();
    let failure = |result: Result<Vec<NodeId>, MountError>| match result {
        Err(MountError::Lower(LowerError::Collection(error))) => error,
        other => panic!("expected a collection error, got {other:?}"),
    };
    let revision = harness.revision;
    let refuse = |harness: &mut Harness, changes| {
        harness.revision = revision;
        let error = failure(harness.show(Some(changes)));
        harness.drive();
        assert_eq!(harness.placed(), shown);
        error
    };
    assert_eq!(
        refuse(
            &mut harness,
            vec![Change::Splice {
                at: 99,
                removed: 2,
                inserted: 2
            }]
        ),
        CollectionError::ChangeOutOfBounds {
            start: 99,
            end: 101,
            len: 100
        }
    );
    assert_eq!(
        refuse(
            &mut harness,
            vec![Change::Splice {
                at: 0,
                removed: 0,
                inserted: 1
            }]
        ),
        CollectionError::ChangedLength {
            expected: 101,
            actual: 100
        }
    );
    harness.entries.borrow_mut()[4].key = 5;
    assert_eq!(
        refuse(
            &mut harness,
            vec![Change::Splice {
                at: 4,
                removed: 1,
                inserted: 1
            }]
        ),
        CollectionError::DuplicateKey
    );
    assert_eq!(
        refuse(&mut harness, vec![Change::Update { rows: 4..5 }]),
        CollectionError::ChangedKey { index: 4 }
    );
    harness.entries.borrow_mut()[4].key = 777;
    harness.revision = revision;
    harness
        .show(Some(vec![Change::Splice {
            at: 4,
            removed: 1,
            inserted: 1,
        }]))
        .unwrap();
    harness.drive();
    assert_eq!(harness.placed()[4].0, 777);
}

#[test]
fn keys_stay_findable_while_rows_come_and_go() {
    let mut harness = Harness::new(entries(300, varied), 40.0);
    harness.show(None).unwrap();
    harness.drive();
    let mut random = Random(77);
    for _ in 0..60 {
        let distance = random.below(1_200) as f32 - 500.0;
        harness.scroll_by(distance);
        harness.drive();
        let mounted: Vec<u64> = harness.placed().iter().map(|(key, ..)| *key).collect();
        for key in 0..300 {
            let found = harness.tree.find_by_key(key);
            assert_eq!(found.is_some(), mounted.contains(&key), "row {key}");
            if let Some(node) = found {
                assert_eq!(harness.tree.get(node).unwrap().key, Some(key));
            }
        }
    }
}

#[test]
fn a_repeated_key_inside_rows_resolves_in_paint_order_after_scrolling() {
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let list = List::new()
        .items(0..400u64)
        .row_key(|key| *key)
        .revision(|key| Some(*key))
        .row(|_| {
            ui::Container::builder()
                .height(40.0)
                .build()
                .with_key("copy")
        })
        .style(
            Style::new()
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0)),
        )
        .estimated_row_height(Length::Px(40.0))
        .virtualize()
        .build();
    let root = view.set_content(&mut tree, vec![list]).unwrap()[0];
    let copy = aqua_ui::hash_key(Key::from("copy"));
    for y in [0.0, 200.0, 900.0, 500.0, 460.0, 0.0] {
        tree.scroll_to(root, Point::new(0.0, y));
        view.compute_layout(&mut tree, Size::new(WIDTH, 200.0), &NaiveMeasurer)
            .unwrap();
        let expected: Vec<NodeId> = tree
            .traverse()
            .into_iter()
            .filter(|node| tree.get(*node).unwrap().key == Some(copy))
            .collect();
        assert!(expected.len() > 4);
        assert_eq!(tree.nodes_with_key(copy), expected);
    }
}

#[test]
fn streaming_growth_follows_the_tail_and_a_paused_reader_stays_put() {
    let mut harness = Harness::new(entries(300, varied), 200.0);
    let root = harness.show(None).unwrap()[0];
    harness
        .view
        .set_collection_follow_mode(&mut harness.tree, root, FollowMode::Tail);
    harness.drive();
    for step in 0..30 {
        if step % 5 == 0 {
            let at = harness.entries.borrow().len();
            harness.entries.borrow_mut().push(Entry {
                key: at as u64,
                version: 0,
                height: 20.0,
            });
            harness
                .show(Some(vec![Change::Splice {
                    at,
                    removed: 0,
                    inserted: 1,
                }]))
                .unwrap();
        } else {
            let last = harness.entries.borrow().len() - 1;
            harness.entries.borrow_mut()[last].height += 20.0;
            harness.entries.borrow_mut()[last].version += 1;
            harness
                .show(Some(vec![Change::Update {
                    rows: last..last + 1,
                }]))
                .unwrap();
        }
        let passes = harness.tree.layout_work().passes;
        harness.drive();
        assert!(harness.tree.layout_work().passes - passes <= 1);
        let (_, top, height) = *harness.placed().last().unwrap();
        assert_eq!(top + height, HEIGHT, "step {step}");
    }
    harness.scroll_by(-300.0);
    harness.drive();
    assert_eq!(
        harness.view.collection_follow_state(root),
        Some(FollowState::Tail {
            is_following: false
        })
    );
    let reading = harness.visible();
    let last = harness.entries.borrow().len() - 1;
    harness.entries.borrow_mut()[last].height += 700.0;
    harness.entries.borrow_mut()[last].version += 1;
    harness
        .show(Some(vec![Change::Update {
            rows: last..last + 1,
        }]))
        .unwrap();
    harness.drive();
    let unmoved = |rows: &[(u64, f32, f32)]| {
        rows.iter()
            .map(|(key, top, _)| (*key, *top))
            .collect::<Vec<_>>()
    };
    assert_eq!(unmoved(&harness.visible()), unmoved(&reading));
}

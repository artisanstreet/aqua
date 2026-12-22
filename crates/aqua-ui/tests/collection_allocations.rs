use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use aqua_core::{Point, Size};
use aqua_reactive::Runtime;
use aqua_ui::binding::View;
use aqua_ui::collection::{
    Change, CollectionDescriptor, CollectionError, CollectionLayout, CollectionRole,
    CollectionSnapshot, CollectionSource, HeightIntent, SnapshotLineage,
};
use aqua_ui::element::{ui, Element, Key};
use aqua_ui::layout::NaiveMeasurer;
use aqua_ui::style::{Length, Style};
use aqua_ui::tree::UiTree;

thread_local! {
    static ALLOCATED: Cell<usize> = const { Cell::new(0) };
}

struct Counting;

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED
            .try_with(|bytes| bytes.set(bytes.get() + layout.size()))
            .ok();
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

struct Rows {
    versions: Rc<RefCell<Vec<u64>>>,
    snapshot: CollectionSnapshot,
    updated: Option<usize>,
}

impl CollectionSource for Rows {
    fn len(&self) -> usize {
        self.versions.borrow().len()
    }
    fn key(&self, index: usize) -> Key {
        Key::Usize(index)
    }
    fn row_key(&self, index: usize) -> u64 {
        index as u64
    }
    fn row_revision(&self, index: usize) -> Option<u64> {
        Some(self.versions.borrow()[index])
    }
    fn snapshot(&self) -> Option<CollectionSnapshot> {
        Some(self.snapshot)
    }
    fn changes_since(&self, revision: u64) -> Option<Vec<Change>> {
        (revision + 1 == self.snapshot.revision).then(|| {
            self.updated
                .map(|row| Change::Update { rows: row..row + 1 })
                .into_iter()
                .collect()
        })
    }
    fn layout(&self, width: f32) -> CollectionLayout {
        CollectionLayout {
            content_width: width,
            column_widths: Vec::new(),
        }
    }
    fn row(&self, index: usize, _: &CollectionLayout) -> Element {
        let version = self.versions.borrow()[index];
        ui::Container::builder()
            .height(30.0 + version as f32 * 8.0)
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

fn allocated_by(work: impl FnOnce()) -> usize {
    let before = ALLOCATED.get();
    work();
    ALLOCATED.get() - before
}

fn frame_costs(rows: usize) -> [usize; 3] {
    let versions = Rc::new(RefCell::new(vec![0; rows]));
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let lineage = SnapshotLineage::new();
    let show = |tree: &mut UiTree, view: &mut View, revision: u64, updated: Option<usize>| {
        let descriptor = CollectionDescriptor::new(
            Rc::new(Rows {
                versions: Rc::clone(&versions),
                snapshot: lineage.at(revision),
                updated,
            }),
            vec![Style::new()
                .width(Length::Pct(100.0))
                .height(Length::Pct(100.0))],
            true,
            30.0,
            4,
        );
        view.set_content(tree, vec![Element::collection(descriptor)])
            .unwrap()[0]
    };
    let drive = |tree: &mut UiTree, view: &mut View| {
        view.compute_layout(tree, Size::new(400.0, 600.0), &NaiveMeasurer)
            .unwrap();
    };
    let root = show(&mut tree, &mut view, 1, None);
    drive(&mut tree, &mut view);
    let middle = rows / 2;
    tree.scroll_to(root, Point::new(0.0, middle as f32 * 30.0));
    drive(&mut tree, &mut view);
    let row = middle + 2;
    let mut least = [usize::MAX; 3];
    for (round, revision) in (1..=12).zip(2..) {
        versions.borrow_mut()[row] = 1 + round % 2;
        let updated = allocated_by(|| {
            show(&mut tree, &mut view, revision, Some(row));
            drive(&mut tree, &mut view);
        });
        let intent = HeightIntent::Fraction(1.0 / round as f32);
        let animated = allocated_by(|| {
            view.set_collection_row_height(&mut tree, root, row as u64, intent);
            drive(&mut tree, &mut view);
        });
        let direction = if round % 2 == 0 { 80.0 } else { -80.0 };
        let scrolled = allocated_by(|| {
            let y = tree.scroll_offset(root).unwrap().y;
            tree.scroll_to(root, Point::new(0.0, y + direction));
            drive(&mut tree, &mut view);
        });
        for (least, cost) in least.iter_mut().zip([updated, animated, scrolled]) {
            *least = cost.min(*least);
        }
    }
    least
}

#[test]
fn frame_allocations_do_not_grow_with_the_number_of_rows() {
    let few = frame_costs(1_000);
    let many = frame_costs(100_000);
    for (few, many) in few.into_iter().zip(many) {
        assert!(
            many <= few + few / 10,
            "allocated {many} bytes with 100,000 rows and {few} with 1,000"
        );
    }
}

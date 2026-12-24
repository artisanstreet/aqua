use aqua_core::Size;
use aqua_reactive::collection::Collection;
use aqua_reactive::Runtime;
use aqua_ui::binding::View;
use aqua_ui::collection::List;
use aqua_ui::element::{Container, Element, Text};
use aqua_ui::incremental::FullLayout;
use aqua_ui::layout::NaiveMeasurer;
use aqua_ui::live::LiveList;
use aqua_ui::style::{px, Style};
use aqua_ui::{TreeWork, UiTree};

struct Screen {
    runtime: Runtime,
    tree: UiTree,
    view: View,
}

impl Screen {
    fn new() -> Self {
        let runtime = Runtime::new();
        let tree = UiTree::new();
        let view = View::new(runtime.create_scope(), tree.command_sink());
        Self {
            runtime,
            tree,
            view,
        }
    }

    fn show(&mut self, content: Element, height: f32) -> TreeWork {
        self.view
            .set_content(&mut self.tree, vec![content])
            .unwrap();
        self.view
            .compute_layout(&mut self.tree, Size::new(200.0, height), &NaiveMeasurer)
            .unwrap();
        self.tree.take_work()
    }
}

fn boxes(count: usize) -> Element {
    Container::column()
        .children((0..count).map(|_| Container::new().height(4.0).build()))
        .build()
}

#[test]
fn a_rebuild_counts_the_elements_it_was_given_and_what_they_changed() {
    let mut screen = Screen::new();
    let mounted = screen.show(boxes(5), 100.0);
    assert_eq!(mounted.elements_built, 6);
    assert_eq!(mounted.nodes_bound, 6);
    assert_eq!(mounted.full_layout, Some(FullLayout::FirstLayout));

    let repeated = screen.show(boxes(5), 100.0);
    assert_eq!(repeated.elements_built, 6);
    assert_eq!(repeated.elements_unchanged, 6);
    assert_eq!(repeated.specs_changed, 0);
    assert_eq!(repeated.nodes_bound, 0);
    assert_eq!(repeated.full_layout, None);
}

#[test]
fn a_full_layout_names_its_reason() {
    let mut screen = Screen::new();
    screen.show(boxes(1), 100.0);
    assert_eq!(
        screen.show(boxes(1), 90.0).full_layout,
        Some(FullLayout::ViewportChanged)
    );
    screen.tree.set_layout_pixel_scale(Some(2.0));
    assert_eq!(
        screen.show(boxes(1), 90.0).full_layout,
        Some(FullLayout::ScaleChanged)
    );
    assert_eq!(
        screen.show(boxes(2), 90.0).full_layout,
        Some(FullLayout::ChangeReachedRoot)
    );
}

fn rows(count: u64, changed: u64) -> Element {
    List::new()
        .items((0..count).collect::<Vec<u64>>())
        .key(|item| *item)
        .revision(move |item| Some(u64::from(*item == changed)))
        .virtualize()
        .estimated_row_height(px(10.0))
        .style(Style::new().height(px(50.0)))
        .overscan(0)
        .row(|item| Text::new(item.to_string()).height(10.0).build())
        .build()
}

#[test]
fn a_list_counts_its_reads_and_only_the_rows_it_builds() {
    let mut screen = Screen::new();
    let mounted = screen.show(rows(1_000, 0), 50.0);
    assert!(mounted.keys_read >= 1_000);
    let window = mounted.rows_built;
    assert!((5..20).contains(&window), "{window} rows were built");

    let changed = screen.show(rows(1_000, 1), 50.0);
    assert_eq!(changed.rows_built, 2);
    assert!(changed.items_compared >= 1_000);
}

#[test]
fn an_append_to_a_live_list_counts_every_pass_over_its_keys() {
    const ROWS: usize = 1_000;
    let mut screen = Screen::new();
    let scope = screen.runtime.create_scope();
    let ids = Collection::new(&scope, (0..ROWS as u64).map(|id| (id, id))).unwrap();
    let list = LiveList::new(ids, |_, id, _| {
        Text::new(id.to_string()).height(10.0).build()
    })
    .style(Style::new().height(px(50.0)));
    screen.show(list.build(), 50.0);
    ids.insert(ROWS as u64, None, ROWS as u64).unwrap();
    screen.tree.drain_commands();
    screen
        .view
        .compute_layout(&mut screen.tree, Size::new(200.0, 50.0), &NaiveMeasurer)
        .unwrap();
    let appended = screen.tree.take_work();
    let copied_and_looked_up = 2 * (ROWS + 1);
    assert!(
        appended.keys_read > copied_and_looked_up,
        "{} keys were counted",
        appended.keys_read
    );
}

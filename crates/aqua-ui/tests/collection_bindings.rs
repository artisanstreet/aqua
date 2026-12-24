use std::cell::Cell;
use std::rc::Rc;

use aqua_core::Size;
use aqua_motion::Easing;
use aqua_reactive::{ReadSignal, Runtime, WriteSignal};
use aqua_ui::binding::View;
use aqua_ui::collection::{
    CollectionDescriptor, CollectionError, CollectionLayout, CollectionRole, CollectionRow,
    CollectionRowRegistration, CollectionSource, ColumnBuilder, List, RowLease, Table,
};
use aqua_ui::element::{ui, Element, Key};
use aqua_ui::layout::NaiveMeasurer;
use aqua_ui::motion::{Motion, Presence};
use aqua_ui::style::{Length, Style};
use aqua_ui::tree::{NodeKind, UiTree};

struct Screen {
    tree: UiTree,
    view: View,
    runtime: Runtime,
    label: ReadSignal<String>,
    relabel: WriteSignal<String>,
}

impl Screen {
    fn new() -> Self {
        let tree = UiTree::new();
        let runtime = Runtime::new();
        let (label, relabel) = runtime.create_scope().signal("before".to_owned());
        let view = View::new(runtime.create_scope(), tree.command_sink());
        Self {
            tree,
            view,
            runtime,
            label,
            relabel,
        }
    }

    fn open(&mut self, list: Element) {
        let page = ui::Container::builder()
            .style(filling())
            .child(list)
            .build();
        self.view.set_content(&mut self.tree, vec![page]).unwrap();
        self.drive(300.0);
    }

    fn update(&mut self, list: Element) {
        self.refresh(list);
        self.drive(300.0);
    }

    fn refresh(&mut self, list: Element) {
        let page = self.view.root().unwrap();
        let node = self.tree.get(page).unwrap().children[0];
        assert!(self
            .view
            .refresh_subtree(&mut self.tree, node, list)
            .unwrap());
    }

    fn drive(&mut self, width: f32) {
        self.view
            .compute_layout(&mut self.tree, Size::new(width, 400.0), &NaiveMeasurer)
            .unwrap();
    }

    fn effects(&self) -> usize {
        self.runtime.stats().effects
    }

    fn texts(&self) -> Vec<String> {
        self.tree
            .traverse()
            .into_iter()
            .filter_map(|node| match &self.tree.get(node)?.kind {
                NodeKind::Text(text) => Some(text.text().to_owned()),
                _ => None,
            })
            .collect()
    }
}

fn filling() -> Style {
    Style::new()
        .width(Length::Pct(100.0))
        .height(Length::Pct(100.0))
}

fn rows(version: u64, status: impl Fn() -> Element + 'static) -> Element {
    List::new()
        .items(0..4u64)
        .row_key(|row| *row)
        .revision(move |_| Some(version))
        .row(move |_| {
            ui::Container::builder()
                .height(30.0)
                .child(status().with_key(1_000 + version))
                .build()
        })
        .style(filling())
        .virtualize()
        .build()
}

#[test]
fn a_row_rebuilt_many_times_keeps_only_its_current_bindings() {
    let mut screen = Screen::new();
    let label = screen.label;
    let status = move || ui::Text::builder().value(label).build();
    screen.open(rows(0, status));
    let effects = screen.effects();
    assert!(effects >= 4);
    for version in 1..50 {
        screen.update(rows(version, status));
        assert_eq!(screen.effects(), effects, "after update {version}");
    }
    screen.relabel.set("after".to_owned());
    screen.runtime.flush();
    screen.drive(300.0);
    assert_eq!(screen.texts(), ["after"; 4]);
}

#[test]
fn a_child_fading_out_of_a_row_stays_live_until_it_is_gone() {
    let mut screen = Screen::new();
    let label = screen.label;
    let status = move || {
        ui::Container::builder()
            .width(80.0)
            .height(20.0)
            .child(ui::Text::builder().value(label).build())
            .presence(Presence::new().exit(Motion::tween(0.2, Easing::Linear)))
            .build()
    };
    screen.open(rows(0, status));
    let effects = screen.effects();
    screen.update(rows(1, status));
    let fading = screen.tree.exiting_nodes();
    assert_eq!(fading.len(), 4);
    screen.relabel.set("after".to_owned());
    screen.runtime.flush();
    screen.drive(300.0);
    assert_eq!(screen.texts(), ["after"; 8]);
    for node in fading {
        assert!(screen.tree.finish_exit(node));
    }
    screen.drive(300.0);
    assert_eq!(screen.texts(), ["after"; 4]);
    assert_eq!(screen.effects(), effects);
}

#[test]
fn a_header_rebuilt_for_each_width_keeps_only_its_current_bindings() {
    let mut screen = Screen::new();
    let label = screen.label;
    let built = Rc::new(Cell::new(0u64));
    let headers = Rc::clone(&built);
    screen.open(
        Table::new()
            .items(0..4u64)
            .row_key(|row| *row)
            .revision(|_| Some(0))
            .columns([ColumnBuilder::new("name")
                .header(move || {
                    headers.set(headers.get() + 1);
                    ui::Container::builder()
                        .child(
                            ui::Text::builder()
                                .value(label)
                                .build()
                                .with_key(headers.get()),
                        )
                        .build()
                })
                .cell(|_: &u64| ui::Container::builder().height(30.0).build())
                .build()])
            .style(filling())
            .virtualize()
            .build(),
    );
    let (effects, first) = (screen.effects(), built.get());
    for width in 1..20 {
        screen.drive(300.0 + width as f32 * 10.0);
    }
    assert!(built.get() >= first + 19);
    assert_eq!(screen.texts(), ["before"]);
    assert_eq!(screen.effects(), effects);
}

struct FadingRows {
    keys: Vec<u64>,
    label: ReadSignal<String>,
    held: Rc<()>,
}

impl CollectionSource for FadingRows {
    fn len(&self) -> usize {
        self.keys.len()
    }
    fn key(&self, index: usize) -> Key {
        Key::U64(self.row_key(index))
    }
    fn row_key(&self, index: usize) -> u64 {
        self.keys[index]
    }
    fn row_revision(&self, _: usize) -> Option<u64> {
        Some(0)
    }
    fn layout(&self, width: f32) -> CollectionLayout {
        CollectionLayout {
            content_width: width,
            column_widths: Vec::new(),
        }
    }
    fn row(&self, _: usize, _: &CollectionLayout) -> Element {
        ui::Container::builder()
            .height(30.0)
            .child(ui::Text::builder().value(self.label).build())
            .presence(Presence::new().exit(Motion::tween(0.2, Easing::Linear)))
            .build()
    }
    fn mount_row(
        &self,
        index: usize,
        layout: &CollectionLayout,
    ) -> Result<CollectionRow, CollectionError> {
        Ok(CollectionRow {
            element: self.row(index, layout),
            registration: CollectionRowRegistration::default(),
            lease: Some(RowLease::new(Rc::clone(&self.held))),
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

fn fading_rows(keys: &[u64], label: ReadSignal<String>, held: &Rc<()>) -> Element {
    Element::collection(CollectionDescriptor::new(
        Rc::new(FadingRows {
            keys: keys.to_vec(),
            label,
            held: Rc::clone(held),
        }),
        vec![filling()],
        true,
        30.0,
        2,
    ))
}

#[test]
fn a_row_fading_out_of_the_list_stays_live_until_it_is_gone() {
    let mut screen = Screen::new();
    let label = screen.label;
    let held = Rc::new(());
    let leases = || Rc::strong_count(&held);
    screen.open(fading_rows(&[1, 2, 3], label, &held));
    let (effects, three_rows) = (screen.effects(), leases());
    screen.update(fading_rows(&[1, 3], label, &held));
    let fading = screen.tree.exiting_nodes();
    assert_eq!(fading.len(), 1);
    screen.relabel.set("after".to_owned());
    screen.runtime.flush();
    screen.drive(300.0);
    assert_eq!(screen.texts(), ["after"; 3]);
    assert_eq!(leases(), three_rows);
    assert!(screen.tree.finish_exit(fading[0]));
    screen.drive(300.0);
    assert_eq!(screen.texts(), ["after"; 2]);
    assert_eq!(leases(), three_rows - 1);
    assert!(screen.effects() < effects);
}

#[test]
fn a_row_returning_before_it_is_gone_keeps_its_node() {
    for fades_first in [true, false] {
        let mut screen = Screen::new();
        let label = screen.label;
        let held = Rc::new(());
        screen.open(fading_rows(&[1, 2, 3], label, &held));
        let (effects, leases) = (screen.effects(), Rc::strong_count(&held));
        let row = screen.tree.find_by_key(2).unwrap();
        let top = screen.tree.rect(row).unwrap().y;
        screen.refresh(fading_rows(&[1, 3], label, &held));
        if fades_first {
            screen.drive(300.0);
            assert!(screen.tree.is_exiting(row));
        }
        screen.update(fading_rows(&[1, 3, 2], label, &held));
        let key = screen.tree.get(row).unwrap().key.unwrap();
        assert_eq!(screen.tree.nodes_with_key(key), [row]);
        assert!(!screen.tree.is_exiting(row));
        assert_eq!(screen.tree.rect(row).unwrap().y, top + 30.0);
        assert_eq!(screen.effects(), effects);
        assert_eq!(Rc::strong_count(&held), leases);
        screen.relabel.set("after".to_owned());
        screen.runtime.flush();
        screen.drive(300.0);
        assert_eq!(screen.texts(), ["after"; 3]);
    }
}

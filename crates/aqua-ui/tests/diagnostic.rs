use aqua_core::{NodeId, Size};
use aqua_reactive::Runtime;
use aqua_ui::binding::View;
use aqua_ui::collection::{ColumnBuilder, List, Table};
use aqua_ui::controls::ResizeHandle;
use aqua_ui::element::{Container, Dropdown, Element, Key, Tabs, Text};
use aqua_ui::layout::NaiveMeasurer;
use aqua_ui::region::When;
use aqua_ui::style::{px, Axis, Style};
use aqua_ui::{UiDiagnostic, UiTree};

fn show(tree: &mut UiTree, view: &mut View, content: Element) {
    view.set_content(tree, vec![content]).unwrap();
    view.compute_layout(tree, Size::new(200.0, 200.0), &NaiveMeasurer)
        .unwrap();
}

fn declared_line(tree: &UiTree, node: NodeId) -> u32 {
    tree.origin(node)
        .expect("invariant: debug builds keep origins")
        .line()
}

#[test]
fn siblings_with_one_key_are_reported_with_both_places() {
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let first = line!() + 1;
    let one = Text::new("one").build().with_key(7u64);
    let second = line!() + 1;
    let two = Text::new("two").build().with_key(7u64);
    let other = Text::new("other").build().with_key(8u64);
    let nested = Container::new().child(Text::new("in").build().with_key(7u64));
    show(
        &mut tree,
        &mut view,
        Container::column()
            .children([one, two, other, nested.build()])
            .build(),
    );
    let reported = tree.take_diagnostics();
    let [UiDiagnostic::DuplicateKey {
        key,
        first: first_at,
        second: second_at,
    }] = reported.as_slice()
    else {
        panic!("expected one duplicate key, got {reported:?}");
    };
    assert_eq!(*key, Key::U64(7));
    assert_eq!((first_at.line(), second_at.line()), (first, second));
    assert_eq!(first_at.file(), file!());
    let message = reported[0].to_string();
    assert!(message.starts_with(&format!("{}:{second}", file!())));
    assert!(message.contains(&format!("{}:{first}", file!())));
}

#[test]
fn nodes_point_at_the_line_that_last_built_them() {
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let mounted = line!() + 1;
    let before = Container::new().child(Text::new("a"));
    show(&mut tree, &mut view, before.build());
    let root = view.root().unwrap();
    assert_eq!(declared_line(&tree, root), mounted);
    let rebuilt = line!() + 1;
    let after = Container::new().child(Text::new("b"));
    show(&mut tree, &mut view, after.build());
    assert_eq!(view.root(), Some(root));
    assert_eq!(declared_line(&tree, root), rebuilt);
}

#[test]
fn generated_nodes_point_at_the_code_that_asked_for_them() {
    let runtime = Runtime::new();
    let mut tree = UiTree::new();
    let mut view = View::new(runtime.create_scope(), tree.command_sink());
    let tabs = line!() + 1;
    let bar = Tabs::new().tabs(vec!["one".into(), "two".into()]).build();
    let row = line!() + 5;
    let list = List::new()
        .items(vec![1u32, 2, 3])
        .key(|item| u64::from(*item))
        .estimated_row_height(px(10.0))
        .row(|item| Text::new(item.to_string()).build())
        .build();
    show(
        &mut tree,
        &mut view,
        Container::column().child(bar).child(list).build(),
    );
    let root = view.root().unwrap();
    let [bar, list] = tree.get(root).unwrap().children[..] else {
        panic!("expected a bar and a list");
    };
    for tab in tree.get(bar).unwrap().children.clone() {
        assert_eq!(declared_line(&tree, tab), tabs);
    }
    assert_eq!(declared_line(&tree, list), row - 4);
    let first_row = tree.get(list).unwrap().children[0];
    assert_eq!(declared_line(&tree, first_row), row);
}

#[test]
fn every_node_of_a_generated_subtree_points_at_its_builder() {
    type Build = fn(&aqua_reactive::Scope) -> Element;
    let built: [(u32, Build, u32); 4] = [
        (line!(), |_| Dropdown::new("pick").build(), line!()),
        (
            line!(),
            |_| ResizeHandle::new(Axis::Row, 5.0, 0.0, 9.0).build(),
            line!(),
        ),
        (
            line!(),
            |scope| {
                let (shown, _) = scope.signal(true);
                When::new(shown, |_| Text::new("yes"), |_| Text::new("no"))
            },
            line!(),
        ),
        (
            line!(),
            |_| {
                let id =
                    ColumnBuilder::new("id").cell(|id: &u64| Text::new(id.to_string()).build());
                Table::new()
                    .items(0..50)
                    .key(|id| *id)
                    .columns([id.build()])
                    .style(Style::new().height(px(60.0)))
                    .virtualize()
                    .build()
            },
            line!(),
        ),
    ];
    for (first, build, last) in built {
        let runtime = Runtime::new();
        let scope = runtime.create_scope();
        let mut tree = UiTree::new();
        let mut view = View::new(runtime.create_scope(), tree.command_sink());
        show(&mut tree, &mut view, build(&scope));
        for node in tree.traverse() {
            let at = tree
                .origin(node)
                .expect("invariant: debug builds keep origins");
            assert_eq!(at.file(), file!(), "{at}");
            assert!((first..=last).contains(&at.line()), "{at}");
        }
    }
}

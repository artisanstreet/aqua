use aqua_core::{
    EditingConventions, InputEvent, Key, KeyEvent, Modifiers, NamedKey, NodeId, Role, Size,
};
use aqua_ui::binding::View;
use aqua_ui::collection::{ColumnBuilder, Table};
use aqua_ui::element::{Container, Element};
use aqua_ui::layout::NaiveMeasurer;
use aqua_ui::style::{px, Axis, Style};
use aqua_ui::tree::UiTree;

struct Rig {
    tree: UiTree,
    _view: View,
    _runtime: aqua_reactive::Runtime,
}

impl Rig {
    fn new(content: Element) -> Self {
        let runtime = aqua_reactive::Runtime::new();
        let mut tree = UiTree::new();
        let mut view = View::new(runtime.create_scope(), tree.command_sink());
        view.set_content(&mut tree, vec![content]).unwrap();
        view.compute_layout(&mut tree, Size::new(400.0, 400.0), &NaiveMeasurer)
            .unwrap();
        Self {
            tree,
            _view: view,
            _runtime: runtime,
        }
    }

    fn press(&mut self, key: Key, modifiers: Modifiers) -> bool {
        aqua_ui::events::dispatch_input(
            &mut self.tree,
            &InputEvent::KeyDown(KeyEvent {
                key,
                modifiers,
                repeat: false,
            }),
        )
    }

    fn arrow(&mut self, key: NamedKey) -> bool {
        self.press(Key::Named(key), Modifiers::NONE)
    }

    fn named(&self, label: &str) -> NodeId {
        self.tree
            .traverse()
            .into_iter()
            .find(|node| self.tree.get(*node).unwrap().semantics.label == label)
            .unwrap()
    }

    fn focused(&self) -> String {
        let node = self.tree.focused().unwrap();
        self.tree.get(node).unwrap().semantics.label.clone()
    }

    fn focus(&mut self, label: &str) {
        let node = self.named(label);
        assert!(self.tree.set_focused(Some(node)));
    }
}

fn item(label: &str, role: Role) -> Element {
    Container::new()
        .style(Style::new().height(px(20.0)).flex_shrink(0.0))
        .build()
        .focusable(true)
        .role(role)
        .aria_label(label)
}

fn composite(role: Role, item_role: Role, labels: &[&str]) -> Element {
    Container::new()
        .style(Style::new().axis(Axis::Column))
        .children(labels.iter().map(|label| item(label, item_role)))
        .build()
        .role(role)
}

#[test]
fn list_arrows_stop_at_the_ends_and_home_end_jump_to_them() {
    let mut rig = Rig::new(composite(
        Role::ListBox,
        Role::Option,
        &["one", "two", "three", "four"],
    ));
    rig.focus("one");
    assert!(rig.arrow(NamedKey::Up));
    assert_eq!(rig.focused(), "one");
    rig.arrow(NamedKey::Down);
    rig.arrow(NamedKey::Down);
    assert_eq!(rig.focused(), "three");
    rig.arrow(NamedKey::End);
    assert_eq!(rig.focused(), "four");
    rig.arrow(NamedKey::Down);
    assert_eq!(rig.focused(), "four");
    rig.arrow(NamedKey::Home);
    assert_eq!(rig.focused(), "one");
}

#[test]
fn menu_arrows_wrap_around_and_skip_disabled_items() {
    let mut rig = Rig::new(
        Container::new()
            .style(Style::new().axis(Axis::Column))
            .child(item("open", Role::MenuItem))
            .child(item("save", Role::MenuItem).disabled(true))
            .child(item("close", Role::MenuItem))
            .build()
            .role(Role::Menu),
    );
    rig.focus("open");
    rig.arrow(NamedKey::Up);
    assert_eq!(rig.focused(), "close");
    rig.arrow(NamedKey::Down);
    assert_eq!(rig.focused(), "open");
    rig.arrow(NamedKey::Down);
    assert_eq!(rig.focused(), "close");
}

#[test]
fn typing_jumps_to_the_next_item_with_a_matching_label() {
    let mut rig = Rig::new(composite(
        Role::ListBox,
        Role::Option,
        &["Apple", "Banana", "Blueberry", "Cherry", "Blackberry"],
    ));
    rig.focus("Apple");
    rig.tree.advance_control_clock(1.0);
    rig.press(Key::Char('b'), Modifiers::NONE);
    assert_eq!(rig.focused(), "Banana");
    rig.tree.advance_control_clock(1.2);
    rig.press(Key::Char('b'), Modifiers::NONE);
    assert_eq!(rig.focused(), "Blueberry");
    rig.tree.advance_control_clock(3.0);
    rig.press(Key::Char('B'), Modifiers::SHIFT);
    rig.tree.advance_control_clock(3.1);
    rig.press(Key::Char('l'), Modifiers::NONE);
    rig.tree.advance_control_clock(3.2);
    rig.press(Key::Char('a'), Modifiers::NONE);
    assert_eq!(rig.focused(), "Blackberry");
    rig.tree.advance_control_clock(5.0);
    rig.press(Key::Char('c'), Modifiers::NONE);
    assert_eq!(rig.focused(), "Cherry");
    rig.tree.advance_control_clock(7.0);
    assert!(!rig.press(Key::Char('z'), Modifiers::NONE));
    assert_eq!(rig.focused(), "Cherry");
}

#[test]
fn space_without_a_pending_prefix_still_activates() {
    let mut rig = Rig::new(composite(Role::ListBox, Role::Option, &["Alpha", "Beta"]));
    rig.focus("Alpha");
    rig.tree.advance_control_clock(1.0);
    rig.press(Key::Char(' '), Modifiers::NONE);
    assert_eq!(rig.focused(), "Alpha");
}

fn tree_item(label: &str, children: Vec<Element>) -> Element {
    Container::new()
        .style(Style::new().axis(Axis::Column))
        .child(
            Container::new()
                .style(Style::new().height(px(20.0)).flex_shrink(0.0))
                .build(),
        )
        .child(
            Container::new()
                .style(Style::new().axis(Axis::Column))
                .children(children)
                .build(),
        )
        .build()
        .focusable(true)
        .role(Role::TreeItem)
        .aria_label(label)
}

#[test]
fn tree_right_enters_children_and_left_returns_to_the_parent() {
    let mut rig = Rig::new(
        Container::new()
            .style(Style::new().axis(Axis::Column))
            .child(tree_item(
                "src",
                vec![
                    item("main.rs", Role::TreeItem),
                    item("lib.rs", Role::TreeItem),
                ],
            ))
            .child(item("README", Role::TreeItem))
            .build()
            .role(Role::Tree),
    );
    rig.focus("src");
    rig.arrow(NamedKey::Right);
    assert_eq!(rig.focused(), "main.rs");
    rig.arrow(NamedKey::Down);
    assert_eq!(rig.focused(), "lib.rs");
    rig.arrow(NamedKey::Left);
    assert_eq!(rig.focused(), "src");
    rig.arrow(NamedKey::Left);
    assert_eq!(rig.focused(), "src");
    rig.arrow(NamedKey::End);
    assert_eq!(rig.focused(), "README");
    rig.arrow(NamedKey::Right);
    assert_eq!(rig.focused(), "README");
}

fn cell(label: String) -> Element {
    Container::new()
        .style(Style::new().height(px(20.0)))
        .build()
        .focusable(true)
        .aria_label(label)
}

fn grid() -> Element {
    Table::new()
        .items(0..4usize)
        .key(|row| *row)
        .columns(["a", "b", "c"].map(|column| {
            ColumnBuilder::new(column)
                .header(move || Container::new().build())
                .cell(move |row: &usize| cell(format!("{column}{row}")))
                .width(px(100.0))
                .build()
        }))
        .style(Style::new().width(px(300.0)).height(px(300.0)))
        .build()
}

#[test]
fn grid_arrows_move_by_cell_and_row_keeping_the_column() {
    let mut rig = Rig::new(grid());
    rig.focus("b1");
    rig.arrow(NamedKey::Right);
    assert_eq!(rig.focused(), "c1");
    rig.arrow(NamedKey::Right);
    assert_eq!(rig.focused(), "c1");
    rig.arrow(NamedKey::Down);
    assert_eq!(rig.focused(), "c2");
    rig.arrow(NamedKey::Home);
    assert_eq!(rig.focused(), "a2");
    rig.arrow(NamedKey::Up);
    assert_eq!(rig.focused(), "a1");
    rig.arrow(NamedKey::End);
    assert_eq!(rig.focused(), "c1");
    rig.press(Key::Named(NamedKey::End), Modifiers::CONTROL);
    assert_eq!(rig.focused(), "c3");
    rig.press(Key::Named(NamedKey::Home), Modifiers::CONTROL);
    assert_eq!(rig.focused(), "a0");
}

#[test]
fn mac_command_arrows_jump_to_the_ends_of_a_list() {
    let mut rig = Rig::new(composite(
        Role::List,
        Role::ListItem,
        &["one", "two", "three"],
    ));
    rig.focus("two");
    rig.press(Key::Named(NamedKey::Down), Modifiers::LOGO);
    assert_eq!(rig.focused(), "two");
    rig.tree.set_editing_conventions(EditingConventions::Mac);
    rig.press(Key::Named(NamedKey::Down), Modifiers::LOGO);
    assert_eq!(rig.focused(), "three");
    rig.press(Key::Named(NamedKey::Up), Modifiers::LOGO);
    assert_eq!(rig.focused(), "one");
}

#[test]
fn typing_navigates_list_items_and_grid_cells() {
    let mut rig = Rig::new(composite(Role::List, Role::ListItem, &["Apple", "Banana"]));
    rig.focus("Apple");
    assert!(rig.press(Key::Char('b'), Modifiers::NONE));
    assert_eq!(rig.focused(), "Banana");
    let mut rig = Rig::new(grid());
    rig.focus("a0");
    assert!(rig.press(Key::Char('c'), Modifiers::SHIFT));
    assert_eq!(rig.focused(), "c0");
    assert!(rig.press(Key::Char('2'), Modifiers::NONE));
    assert_eq!(rig.focused(), "c2");
    assert!(!rig.press(Key::Char('a'), Modifiers::CONTROL));
    assert_eq!(rig.focused(), "c2");
}

#[test]
fn typing_in_a_plain_list_of_controls_is_left_to_the_app() {
    let mut rig = Rig::new(composite(Role::List, Role::Button, &["Apple", "Banana"]));
    rig.focus("Apple");
    assert!(!rig.press(Key::Char('b'), Modifiers::NONE));
    assert_eq!(rig.focused(), "Apple");
}

#[test]
fn a_list_laid_out_in_a_row_moves_with_left_and_right() {
    let mut rig = Rig::new(
        Container::new()
            .style(Style::new().axis(Axis::Row))
            .children(["one", "two", "three"].map(|label| {
                Container::new()
                    .style(
                        Style::new()
                            .width(px(40.0))
                            .height(px(20.0))
                            .flex_shrink(0.0),
                    )
                    .build()
                    .focusable(true)
                    .role(Role::Option)
                    .aria_label(label)
            }))
            .build()
            .role(Role::ListBox),
    );
    rig.focus("one");
    assert!(rig.arrow(NamedKey::Right));
    assert_eq!(rig.focused(), "two");
    rig.arrow(NamedKey::Right);
    rig.arrow(NamedKey::Right);
    assert_eq!(rig.focused(), "three");
    rig.arrow(NamedKey::Left);
    assert_eq!(rig.focused(), "two");
    assert!(!rig.arrow(NamedKey::Down));
    assert_eq!(rig.focused(), "two");
}

fn tab(rig: &mut Rig, reverse: bool) {
    let modifiers = match reverse {
        true => Modifiers::SHIFT,
        false => Modifiers::NONE,
    };
    rig.press(Key::Named(NamedKey::Tab), modifiers);
}

fn between_buttons(list: Element) -> Element {
    Container::new()
        .style(Style::new().axis(Axis::Column))
        .child(item("before", Role::Button))
        .child(list)
        .child(item("after", Role::Button))
        .build()
}

#[test]
fn a_list_box_is_one_tab_stop_that_remembers_its_last_option() {
    let mut rig = Rig::new(between_buttons(composite(
        Role::ListBox,
        Role::Option,
        &["one", "two", "three"],
    )));
    rig.focus("before");
    tab(&mut rig, false);
    assert_eq!(rig.focused(), "one");
    rig.arrow(NamedKey::Down);
    tab(&mut rig, false);
    assert_eq!(rig.focused(), "after");
    tab(&mut rig, true);
    assert_eq!(rig.focused(), "two");
    tab(&mut rig, true);
    assert_eq!(rig.focused(), "before");
}

#[test]
fn a_list_box_is_entered_at_its_selected_option() {
    let mut rig = Rig::new(between_buttons(
        Container::new()
            .style(Style::new().axis(Axis::Column))
            .child(item("one", Role::Option))
            .child(item("two", Role::Option))
            .child(item("three", Role::Option).aria_selected(true))
            .build()
            .role(Role::ListBox),
    ));
    rig.focus("after");
    tab(&mut rig, true);
    assert_eq!(rig.focused(), "three");
}

#[test]
fn a_plain_list_keeps_a_tab_stop_on_every_control() {
    let mut rig = Rig::new(between_buttons(composite(
        Role::List,
        Role::ListItem,
        &["one", "two"],
    )));
    rig.focus("before");
    tab(&mut rig, false);
    assert_eq!(rig.focused(), "one");
    tab(&mut rig, false);
    assert_eq!(rig.focused(), "two");
    tab(&mut rig, false);
    assert_eq!(rig.focused(), "after");
}

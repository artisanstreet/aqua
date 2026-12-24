use std::cell::Cell;
use std::rc::Rc;

use aqua_core::{InputEvent, Key, KeyEvent, Modifiers, NamedKey, NodeId, Role};
use aqua_runtime::{PopupOptions, Runtime};
use aqua_text::{SharedFonts, SharedRuns};
use aqua_ui::collection::List;
use aqua_ui::element::{ui, Element};
use aqua_ui::style::{px, Axis, Style};

fn tab(runtime: &mut Runtime, reverse: bool) {
    runtime.handle_input(&InputEvent::KeyDown(KeyEvent {
        key: Key::Named(NamedKey::Tab),
        modifiers: match reverse {
            true => Modifiers::SHIFT,
            false => Modifiers::NONE,
        },
        repeat: false,
    }));
    runtime.build_frame().unwrap();
}

fn button(selector: String) -> Element {
    focus_counted(selector, Rc::new(Cell::new(0)))
}

fn focus_counted(selector: String, focused: Rc<Cell<usize>>) -> Element {
    ui::Button::builder()
        .style(
            Style::new()
                .width(px(300.0))
                .height(px(32.0))
                .flex_shrink(0.0),
        )
        .build()
        .debug_selector(selector)
        .on_focus_change(move |gained| {
            if gained {
                focused.set(focused.get() + 1);
            }
        })
}

fn virtual_rows() -> Runtime {
    virtual_rows_counting(Rc::new(Cell::new(0)))
}

fn virtual_rows_counting(after_focused: Rc<Cell<usize>>) -> Runtime {
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime
        .mount(|_| {
            ui::Container::new()
                .style(
                    Style::new()
                        .axis(Axis::Column)
                        .width(px(300.0))
                        .height(px(400.0)),
                )
                .child(button("before".into()))
                .child(
                    List::new()
                        .items(0..200usize)
                        .key(|index| *index)
                        .row(|index| button(format!("row-{index}")))
                        .virtualize()
                        .estimated_row_height(px(32.0))
                        .overscan(1)
                        .style(Style::new().width(px(300.0)).height(px(320.0)))
                        .build(),
                )
                .child(focus_counted("after".into(), after_focused.clone()))
                .build()
        })
        .unwrap();
    runtime.set_viewport(300.0, 400.0, 1.0);
    runtime.build_frame().unwrap();
    runtime
}

fn row(runtime: &Runtime, index: usize) -> Option<NodeId> {
    runtime.find_debug_selector(&format!("row-{index}"))
}

fn last_mounted(runtime: &Runtime) -> usize {
    (0..200)
        .take_while(|index| row(runtime, *index).is_some())
        .last()
        .unwrap()
}

fn focused_row(runtime: &Runtime) -> Option<usize> {
    let focused = runtime.tree().focused()?;
    (0..200).find(|index| row(runtime, *index) == Some(focused))
}

#[test]
fn tab_walks_into_rows_that_were_not_mounted_and_back() {
    let mut runtime = virtual_rows();
    let last = last_mounted(&runtime);
    assert!(last < 40);
    for _ in 0..=last + 1 {
        tab(&mut runtime, false);
    }
    assert_eq!(focused_row(&runtime), Some(last));
    tab(&mut runtime, false);
    assert_eq!(focused_row(&runtime), Some(last + 1));
    tab(&mut runtime, false);
    assert_eq!(focused_row(&runtime), Some(last + 2));
    let focused = runtime.tree().focused().unwrap();
    let list = std::iter::successors(Some(focused), |node| runtime.tree().get(*node)?.parent)
        .find(|node| runtime.tree().scroll_offset(*node).is_some())
        .unwrap();
    let view = runtime.tree().visual_rect(list).unwrap();
    let shown = runtime.tree().visual_rect(focused).unwrap();
    assert!(shown.y >= view.y && shown.bottom() <= view.bottom() + 0.5);
    tab(&mut runtime, true);
    assert_eq!(focused_row(&runtime), Some(last + 1));
}

#[test]
fn tab_enters_a_scrolled_list_at_its_first_row_and_shift_tab_at_its_last() {
    let mut runtime = virtual_rows();
    let before = runtime.find_debug_selector("before").unwrap();
    for _ in 0..60 {
        tab(&mut runtime, false);
    }
    assert!(row(&runtime, 0).is_none());
    runtime.tree_mut().set_focused(Some(before));
    tab(&mut runtime, false);
    assert_eq!(focused_row(&runtime), Some(0));
    let after = runtime.find_debug_selector("after").unwrap();
    runtime.tree_mut().set_focused(Some(after));
    tab(&mut runtime, true);
    assert_eq!(focused_row(&runtime), Some(199));
}

#[test]
fn tab_into_an_unmounted_row_never_focuses_the_control_after_the_list() {
    let after_focused = Rc::new(Cell::new(0));
    let mut runtime = virtual_rows_counting(after_focused.clone());
    let last = last_mounted(&runtime);
    let focused = row(&runtime, last).unwrap();
    runtime.tree_mut().set_focused(Some(focused));
    runtime.build_frame().unwrap();
    tab(&mut runtime, false);
    assert_eq!(focused_row(&runtime), Some(last + 1));
    assert_eq!(after_focused.get(), 0);
}

fn press(runtime: &mut Runtime, key: NamedKey) {
    runtime.handle_input(&InputEvent::KeyDown(KeyEvent {
        key: Key::Named(key),
        modifiers: Modifiers::NONE,
        repeat: false,
    }));
    runtime.build_frame().unwrap();
}

#[test]
fn arrows_and_end_reach_rows_a_virtualized_list_has_not_mounted() {
    let mut runtime = virtual_rows();
    let last = last_mounted(&runtime);
    let node = row(&runtime, last).unwrap();
    runtime.tree_mut().set_focused(Some(node));
    press(&mut runtime, NamedKey::Down);
    assert_eq!(focused_row(&runtime), Some(last + 1));
    press(&mut runtime, NamedKey::End);
    assert_eq!(focused_row(&runtime), Some(199));
    press(&mut runtime, NamedKey::Up);
    assert_eq!(focused_row(&runtime), Some(198));
    press(&mut runtime, NamedKey::Home);
    assert_eq!(focused_row(&runtime), Some(0));
}

fn menu_item(label: &str) -> Element {
    ui::Container::new()
        .style(
            Style::new()
                .width(px(120.0))
                .height(px(24.0))
                .flex_shrink(0.0),
        )
        .build()
        .focusable(true)
        .role(Role::MenuItem)
        .aria_label(label)
        .debug_selector(label)
}

#[test]
fn right_opens_a_submenu_and_left_closes_it_back_to_its_item() {
    let mut runtime = Runtime::new(SharedFonts::new(), SharedRuns::new());
    runtime
        .mount(|_| {
            ui::Container::new()
                .style(Style::new().axis(Axis::Column).width(px(120.0)))
                .child(menu_item("open"))
                .child(menu_item("recent").popup(PopupOptions::menu(), || {
                    ui::Container::new()
                        .style(
                            Style::new()
                                .axis(Axis::Column)
                                .width(px(120.0))
                                .height(px(48.0)),
                        )
                        .child(menu_item("first.txt"))
                        .child(menu_item("second.txt"))
                        .build()
                }))
                .build()
                .role(Role::Menu)
        })
        .unwrap();
    runtime.set_viewport(400.0, 300.0, 1.0);
    runtime.build_frame().unwrap();
    let recent = runtime.find_debug_selector("recent").unwrap();
    runtime.tree_mut().set_focused(Some(recent));
    press(&mut runtime, NamedKey::Right);
    let first = runtime.find_debug_selector("first.txt").unwrap();
    assert_eq!(runtime.tree().focused(), Some(first));
    press(&mut runtime, NamedKey::Down);
    assert_eq!(
        runtime.tree().focused(),
        runtime.find_debug_selector("second.txt")
    );
    press(&mut runtime, NamedKey::Left);
    assert_eq!(runtime.tree().focused(), Some(recent));
    assert!(runtime.find_debug_selector("first.txt").is_none());
    press(&mut runtime, NamedKey::Left);
    assert_eq!(runtime.tree().focused(), Some(recent));
}

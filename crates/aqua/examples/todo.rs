#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use aqua::config::{Theme, Titlebar};
use aqua::prelude::*;
use aqua::ui::{Button, Checkbox, ControlTheme, TextInput};
use aqua::{pct, px, Aqua, Context, IntoView, Style, UiApp};
use aqua_reactive::{ReadSignal, Scope};
use aqua_ui::element::Element;
use std::cell::RefCell;
use std::rc::Rc;
use taffy::style::{AlignItems, JustifyContent};

#[path = "../tests/support/mod.rs"]
mod support;

#[derive(Clone, Debug, PartialEq)]
struct Todo {
    id: u64,
    title: String,
    done: bool,
}

type TodoDeps = (ReadSignal<Vec<Todo>>,);
type TodoInput = (Vec<Todo>,);
const THEME: ControlTheme = ControlTheme::Dark;

const PAGE: Style = aqua::style::Style::new()
    .width(pct(100.0))
    .height(pct(100.0))
    .column()
    .align(AlignItems::CENTER)
    .padding(px(28.0))
    .background(THEME.background())
    .text_color(THEME.foreground());
const TOP_STRIP: Style = aqua::style::Style::new().width(pct(100.0)).height(px(40.0));
const CONTENT: Style = aqua::style::Style::new()
    .width(pct(100.0))
    .max_width(px(640.0))
    .column()
    .gap(22.0);
const ROW: Style = aqua::style::Style::new()
    .row()
    .align(AlignItems::CENTER)
    .gap(10.0)
    .width(pct(100.0));
const HEADER: Style = aqua::style::Style::new()
    .row()
    .align(AlignItems::CENTER)
    .justify(JustifyContent::SPACE_BETWEEN)
    .width(pct(100.0));
const TASKS: Style = aqua::style::Style::new().column().gap(8.0);
const HERO: Style = Style::new().font_size(27.0);
const FIELD: Style = Style::new()
    .flex_grow(1.0)
    .width(px(0.0))
    .min_width(px(0.0));
const CHECK_ROW: Style = Style::new()
    .flex_grow(1.0)
    .width(px(0.0))
    .min_width(px(0.0))
    .text_wrap(true);

fn todo_row(t: &Todo, todos_w: &aqua_reactive::WriteSignal<Vec<Todo>>) -> Element {
    let toggle_write = *todos_w;
    let toggle_id = t.id;
    let remove_write = *todos_w;
    let remove_id = t.id;
    aqua::ui::Container::new()
        .style(ROW)
        .child(
            Checkbox::new(t.title.clone())
                .checked(t.done)
                .style(CHECK_ROW)
                .on_toggle(move || {
                    toggle_write.update(|v| {
                        if let Some(item) = v.iter_mut().find(|x| x.id == toggle_id) {
                            item.done = !item.done;
                        }
                    })
                })
                .build(),
        )
        .child(
            Button::new("Remove")
                .on_activate(move || remove_write.update(|v| v.retain(|x| x.id != remove_id)))
                .build(),
        )
        .build()
        .with_key(t.id)
}

fn todo_view(
    scope: &Scope,
    initial: Vec<Todo>,
) -> (TodoDeps, impl FnMut(TodoInput) -> Element + 'static + use<>) {
    let (todos_r, todos_w) = scope.signal(initial);
    let (draft_r, draft_w) = scope.signal(String::new());
    let next_id = Rc::new(RefCell::new(1u64));
    let add: Rc<dyn Fn()> = {
        Rc::new(move || {
            let title = draft_r.get().trim().to_string();
            if title.is_empty() {
                return;
            }
            let id = *next_id.borrow();
            *next_id.borrow_mut() = id + 1;
            todos_w.update(|v| {
                v.push(Todo {
                    id,
                    title,
                    done: false,
                })
            });
            draft_w.set(String::new());
        })
    };
    let render = move |(todos,): TodoInput| -> Element {
        let done = todos.iter().filter(|t| t.done).count();
        let total = todos.len();
        let count = format!("{done}/{total}");
        let add_submit = Rc::clone(&add);
        let add_click = Rc::clone(&add);
        let header = aqua::ui::Container::new()
            .styles([HEADER])
            .child(aqua::ui::Text::new("Tasks").styles([HERO]).build())
            .child(aqua::ui::Text::new(count).build())
            .build();

        let field = TextInput::new((draft_r, draft_w))
            .style(FIELD)
            .placeholder("New task")
            .on_submit(move || add_submit())
            .build();
        let entry_row = aqua::ui::Container::new()
            .styles([ROW])
            .child(field)
            .child(Button::new("Add").on_activate(move || add_click()).build())
            .build();

        let rows = todos.iter().map(|t| todo_row(t, &todos_w));
        let mut tasks = aqua::ui::Container::new().styles([TASKS]);
        if todos.is_empty() {
            tasks = tasks.child(aqua::ui::Text::new("No tasks").build());
        } else {
            tasks = tasks.children(rows);
        }

        let content = aqua::ui::Container::new()
            .styles([CONTENT])
            .child(header)
            .child(entry_row)
            .child(tasks.build())
            .build();

        let page = aqua::ui::Container::new().style(PAGE);
        page.child(aqua::ui::Container::new().styles([TOP_STRIP]).build())
            .child(content)
            .build()
    };
    ((todos_r,), render)
}

#[expect(deprecated)]
fn todo_app(cx: &Context) -> impl IntoView + use<> {
    let (deps, render) = todo_view(cx.scope(), Vec::new());
    cx.view(deps, render)
}

fn headless_demo() -> Result<(), String> {
    use aqua_core::InputEvent;
    use aqua_ui::tree::NodeKind;

    let aqua = Aqua::new(AquaConfig::default())?;
    let mut app = UiApp::new(aqua.fonts().clone(), aqua.runs().clone());
    let (deps, render) = todo_view(app.scope(), Vec::new());
    app.mount_reactive(deps, render)
        .map_err(|e| format!("mount failed: {e}"))?;
    app.set_viewport(760.0, 560.0, 1.0);

    let build = |app: &mut UiApp| {
        app.sync().map_err(|e| e.to_string())?;
        app.build_frame().map(|_| ()).map_err(|e| e.to_string())
    };
    fn press(app: &mut UiApp, at: aqua_core::Point) {
        use aqua_core::{InputEvent, PointerButton, PointerDetail, PointerEvent, PointerKind};
        let event = |pressed: bool| {
            let pe = PointerEvent {
                contact: 0,
                kind: PointerKind::Mouse,
                position: at,
                buttons: if pressed { 1 } else { 0 },
                detail: PointerDetail::NOT_REPORTED,
            };
            if pressed {
                InputEvent::PointerDown(pe, PointerButton::Primary)
            } else {
                InputEvent::PointerUp(pe, PointerButton::Primary)
            }
        };
        assert!(app.handle_input(&event(true)), "press down consumed");
        app.handle_input(&event(false));
    }
    fn center_of(app: &UiApp, node: aqua_core::NodeId) -> aqua_core::Point {
        let r = app.tree().rect(node).expect("node rect");
        aqua_core::Point::new(r.x + r.w * 0.5, r.y + r.h * 0.5)
    }
    fn labeled(app: &UiApp, label: &str) -> aqua_core::NodeId {
        use aqua_ui::tree::NodeKind;
        app.tree()
            .traverse()
            .into_iter()
            .filter_map(|n| {
                let is_label = matches!(
                    app.tree().get(n).map(|r| &r.kind),
                    Some(NodeKind::Text(t)) if t.text() == label
                );
                is_label
                    .then(|| app.tree().get(n).and_then(|r| r.parent))
                    .flatten()
            })
            .next()
            .unwrap_or_else(|| panic!("control labeled {label:?}"))
    }
    fn row_titles(app: &UiApp) -> Vec<String> {
        use aqua_ui::tree::NodeKind;
        app.tree()
            .traverse()
            .into_iter()
            .filter_map(|n| match app.tree().get(n).map(|r| &r.kind) {
                Some(NodeKind::Text(t)) if !t.is_editable() && !t.text().is_empty() => {
                    Some(t.text().to_string())
                }
                _ => None,
            })
            .collect()
    }

    build(&mut app)?;
    println!(
        "mounted: scene ops={} text_runs={} build_error={:?}",
        app.scene().ordered().count(),
        app.text_run_count(),
        app.build_error()
    );

    let field = app
        .tree()
        .traverse()
        .into_iter()
        .find(|n| matches!(app.tree().get(*n).map(|r| &r.kind), Some(NodeKind::Text(t)) if t.is_editable()))
        .expect("bound input field");
    app.tree_mut().set_focused(Some(field));
    assert!(app.handle_input(&InputEvent::TextInput {
        text: "Buy milk".to_string()
    }));
    build(&mut app)?;
    println!("typed: text_runs={}", app.text_run_count());

    let at = center_of(&app, labeled(&app, "Add"));
    press(&mut app, at);
    build(&mut app)?;
    let rows = row_titles(&app);
    println!(
        "after add: rows={rows:?} scene_ops={}",
        app.scene().ordered().count()
    );
    assert!(rows.iter().any(|t| t == "Buy milk"), "added row renders");

    let at = center_of(&app, labeled(&app, "Buy milk"));
    press(&mut app, at);
    build(&mut app)?;
    let header = row_titles(&app);
    println!("after toggle: rows={header:?}");
    assert!(
        header.iter().any(|t| t.contains("1/1")),
        "toggle marks one done: {header:?}"
    );

    let at = center_of(&app, labeled(&app, "Remove"));
    press(&mut app, at);
    build(&mut app)?;
    let rows = row_titles(&app);
    println!(
        "after remove: rows={rows:?} scene_ops={} text_runs={} build_error={:?}",
        app.scene().ordered().count(),
        app.text_run_count(),
        app.build_error()
    );
    assert!(!rows.iter().any(|t| t == "Buy milk"), "removed row is gone");
    assert_eq!(app.build_error(), None);
    Ok(())
}

fn preview(path: &str) -> Result<(), String> {
    let fonts = SharedFonts::new();
    let runs = SharedRuns::new();
    let mut app = UiApp::new(fonts.clone(), runs.clone());
    let (deps, render) = todo_view(
        app.scope(),
        vec![
            Todo {
                id: 10,
                title: "Give the little things some attention".into(),
                done: false,
            },
            Todo {
                id: 11,
                title: "Make time for a walk".into(),
                done: false,
            },
            Todo {
                id: 12,
                title: "Start with one small thing".into(),
                done: true,
            },
        ],
    );
    app.mount_reactive(deps, render)
        .map_err(|e| e.to_string())?;
    let input = app.tree().traverse().into_iter().find(|id| matches!(&app.tree().get(*id).unwrap().kind, aqua_ui::tree::NodeKind::Text(t) if t.is_editable())).unwrap();
    app.tree_mut().set_focused(Some(input));
    app.set_viewport(760.0, 560.0, 1.0);
    app.build_frame().map_err(|e| e.to_string())?;
    let mut painter = support::painters(&fonts, &runs)
        .pop()
        .ok_or_else(|| "no painter available".to_string())?;
    let frame = painter.paint(app.scene(), aqua_core::Size::new(760.0, 560.0), 1.0);
    let pixels = frame.rgba8;
    image::RgbaImage::from_raw(760, 560, pixels)
        .unwrap()
        .save(path)
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn main() -> Result<(), aqua::Error> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(index) = args.iter().position(|arg| arg == "--preview") {
        let path = args
            .get(index + 1)
            .ok_or_else(|| aqua::Error::Init("--preview requires a PNG path".to_string()))?;
        return preview(path).map_err(aqua::Error::Init);
    }
    if std::env::args().any(|a| a == "--headless") {
        return headless_demo().map_err(aqua::Error::Init);
    }
    aqua::App::new()
        .config(
            aqua::Config::default().window(
                aqua::Window::new()
                    .title("Aqua — Tasks")
                    .size(px(760.0), px(560.0))
                    .min_size(px(480.0), px(360.0))
                    .theme(Theme::Dark)
                    .titlebar(Titlebar::Overlay),
            ),
        )
        .run_with_context(todo_app)
}

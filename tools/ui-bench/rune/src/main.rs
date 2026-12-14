use rune::{el, row, text, AppSpec, Color, Cx, El, TextStyle, Tx};
use scene::{Item, Rect, ACCENT, ADVANCE, BACKGROUND, BUTTON, FONT, HEIGHT, SCALE, TITLE, WIDTH};

struct Monitor {
    items: Vec<Item>,
    sample: u32,
}

fn place(element: El, rect: Rect) -> El {
    element
        .absolute(rect.x as f32, rect.y as f32)
        .size(rect.width as f32, rect.height as f32)
}

fn view(monitor: &Monitor, _: &mut Cx<Monitor>) -> El {
    let scale = SCALE.map(Color::srgb);
    el().w_full()
        .h_full()
        .fill(Color::srgb(BACKGROUND))
        .children(monitor.items.iter().map(|&item| {
            match item {
                Item::Block(rect, fill) => place(el(), rect).fill(Color::srgb(fill)),
                Item::Cell(rect, row, col) => {
                    place(el(), rect).fill(scale[scene::level(row, col, monitor.sample)])
                }
                Item::Text(rect, field, size, ink) => place(row(), rect).center_y().child(
                    text(field.value(monitor.sample))
                        .font(TextStyle::new(size as f32, 400.0))
                        .color(Color::srgb(ink)),
                ),
                Item::Button => place(el(), BUTTON)
                    .key("advance")
                    .role("button")
                    .label(ADVANCE)
                    .center()
                    .fill(Color::srgb(ACCENT))
                    .radius(7.0)
                    .on_press(|monitor: &mut Monitor, tx: &mut Tx| {
                        tx.instant();
                        monitor.sample += 1;
                    })
                    .child(
                        text(ADVANCE)
                            .font(TextStyle::new(15.0, 400.0))
                            .color(Color::srgb(BACKGROUND)),
                    ),
            }
        }))
}

fn main() {
    rune::run(AppSpec {
        families: (FONT, "ui-monospace"),
        ..AppSpec::new(
            TITLE,
            (WIDTH as f32, HEIGHT as f32),
            || Monitor {
                items: scene::layout(),
                sample: 0,
            },
            view,
        )
    });
}

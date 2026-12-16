use gpui::{
    div, prelude::*, px, rgb, size, App, Bounds, Context, Div, Window, WindowBounds, WindowOptions,
};
use scene::{Item, Rect, ACCENT, ADVANCE, BACKGROUND, BUTTON, FONT, HEIGHT, SCALE, WIDTH};

struct Monitor {
    items: Vec<Item>,
    sample: u32,
}

fn place(rect: Rect) -> Div {
    div()
        .absolute()
        .left(px(rect.x as f32))
        .top(px(rect.y as f32))
        .w(px(rect.width as f32))
        .h(px(rect.height as f32))
}

impl Render for Monitor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = SCALE.map(rgb);
        div()
            .size_full()
            .bg(rgb(BACKGROUND))
            .font_family(FONT)
            .children(self.items.iter().map(|&item| {
                match item {
                    Item::Block(rect, fill) => place(rect).bg(rgb(fill)).into_any_element(),
                    Item::Cell(rect, row, col) => place(rect)
                        .bg(scale[scene::level(row, col, self.sample)])
                        .into_any_element(),
                    Item::Text(rect, field, size, ink) => place(rect)
                        .flex()
                        .items_center()
                        .text_size(px(size as f32))
                        .line_height(px(size as f32 + 6.0))
                        .text_color(rgb(ink))
                        .child(field.value(self.sample))
                        .into_any_element(),
                    Item::Button => place(BUTTON)
                        .id("advance")
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(7.0))
                        .bg(rgb(ACCENT))
                        .text_color(rgb(BACKGROUND))
                        .text_size(px(15.0))
                        .child(ADVANCE)
                        .on_click(cx.listener(|monitor, _, _, cx| {
                            monitor.sample += 1;
                            cx.notify();
                        }))
                        .into_any_element(),
                }
            }))
    }
}

fn main() {
    gpui_platform::application().run(|cx: &mut App| {
        let bounds = Bounds::centered(None, size(px(WIDTH as f32), px(HEIGHT as f32)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: None,
                ..Default::default()
            },
            |_, cx| {
                cx.new(|_| Monitor {
                    items: scene::layout(),
                    sample: 0,
                })
            },
        )
        .detach_and_log_err(cx);
        cx.activate(true);
    });
}

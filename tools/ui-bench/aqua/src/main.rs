use aqua::property::Background;
use aqua::style::{px, Align, Justify, Oklch, Style};
use aqua::ui::{Button, Container, Element, Text};
use aqua::{App, Config, Scope, Titlebar, Window};
use aqua_text::{FontFamily, TextStyle};
use scene::{
    Item, Label, Rect, ACCENT, ADVANCE, BACKGROUND, BUTTON, FONT, HEIGHT, SCALE, TITLE, WIDTH,
};

fn color(rgb: u32) -> Oklch {
    let [_, r, g, b] = rgb.to_be_bytes();
    Oklch::from_srgb8(r, g, b, 1.0)
}

fn place(rect: Rect) -> Style {
    Style::new()
        .absolute_at(Some(rect.x as f32), Some(rect.y as f32), None, None)
        .width(px(rect.width as f32))
        .height(px(rect.height as f32))
}

fn label(text: Text, size: u32, ink: u32) -> Text {
    text.text_style(TextStyle {
        families: vec![FontFamily::Named(FONT.into())],
        size_px: size as f32,
        line_height_px: size as f32 + 6.0,
        ..Default::default()
    })
    .color(color(ink))
}

fn monitor(scope: &Scope) -> Element {
    let (sample, update) = scope.signal(0u32);
    let scale = SCALE.map(color);
    let children = scene::layout().into_iter().map(|item| -> Element {
        match item {
            Item::Block(rect, fill) => Container::new().style(place(rect)).fill(color(fill)).into(),
            Item::Cell(rect, row, col) => {
                let fill = scope.derive(move |deps| {
                    let current = deps.track(sample);
                    move || scale[scene::level(row, col, current.get())]
                });
                Container::new()
                    .style(place(rect))
                    .bind(Background, fill)
                    .into()
            }
            Item::Text(rect, field, size, ink) => {
                let text = match field {
                    Label::Static(value) => Text::new(value),
                    _ => Text::new(scope.derive(move |deps| {
                        let current = deps.track(sample);
                        move || field.value(current.get())
                    })),
                };
                Container::row()
                    .style(place(rect))
                    .align(Align::Center)
                    .child(label(text, size, ink))
                    .into()
            }
            Item::Button => Button::builder()
                .style(place(BUTTON))
                .fill(color(ACCENT))
                .radius(7)
                .align(Align::Center)
                .justify(Justify::Center)
                .on_activate(move || update.update(|n| *n += 1))
                .child(label(Text::new(ADVANCE), 15, BACKGROUND))
                .into(),
        }
    });
    Container::new()
        .width(px(WIDTH as f32))
        .height(px(HEIGHT as f32))
        .fill(color(BACKGROUND))
        .children(children)
        .into()
}

fn main() -> Result<(), aqua::Error> {
    let window = Window::new()
        .title(TITLE)
        .titlebar(Titlebar::Hidden)
        .size(px(WIDTH as f32), px(HEIGHT as f32));
    App::new()
        .config(Config::new("com.artisanstreet.activity").window(window))
        .run(monitor)
}

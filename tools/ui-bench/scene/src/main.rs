use scene::{Item, Label, Rect};
use serde_json::{json, Value};

fn bounds(rect: Rect) -> Value {
    json!({ "x": rect.x, "y": rect.y, "width": rect.width, "height": rect.height })
}

fn color(rgb: u32) -> String {
    format!("#{rgb:06x}")
}

fn layout() -> Value {
    let mut text = Vec::new();
    let mut blocks = Vec::new();
    for item in scene::layout() {
        match item {
            Item::Text(rect, label, size, ink) => {
                let (field, row) = match label {
                    Label::Static(_) => ("static", 0),
                    Label::Sample => ("sample", 0),
                    Label::Latency(row) => ("latency", row),
                    Label::Requests(row) => ("requests", row),
                };
                text.push(json!({
                    "bounds": bounds(rect), "field": field, "row": row,
                    "value": label.value(0), "size": size, "color": color(ink),
                }));
            }
            Item::Block(rect, fill) => {
                blocks.push(json!({ "bounds": bounds(rect), "color": color(fill) }))
            }
            Item::Cell(..) | Item::Button => {}
        }
    }
    json!({
        "text": text, "blocks": blocks, "scale": scene::SCALE.map(color),
        "rows": scene::SERVICES.len(), "columns": scene::COLUMNS,
        "cell": bounds(scene::cell_rect(0, 0)), "step_x": scene::STEP_X, "step_y": scene::STEP_Y,
        "button": bounds(scene::BUTTON), "advance": scene::ADVANCE, "font": scene::FONT,
        "background": color(scene::BACKGROUND), "accent": color(scene::ACCENT),
        "width": scene::WIDTH, "height": scene::HEIGHT, "title": scene::TITLE,
    })
}

fn main() {
    println!("{}", layout());
}

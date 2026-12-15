pub const WIDTH: u32 = 1024;
pub const HEIGHT: u32 = 720;
pub const TITLE: &str = "Service activity";
pub const FONT: &str = if cfg!(target_os = "macos") {
    "Arial"
} else {
    "DejaVu Sans"
};
pub const BACKGROUND: u32 = 0x10161f;
pub const INK: u32 = 0xe6eef7;
pub const SECONDARY: u32 = 0xa5b6c9;
pub const ACCENT: u32 = 0x7de2cc;
pub const SCALE: [u32; 8] = [
    0x213349, 0x2c4965, 0x336486, 0x35849c, 0x36a6a9, 0x67cebb, 0xabe1b4, 0xf3c370,
];
pub const SERVICES: [&str; 16] = [
    "Gateway",
    "Identity",
    "Workspaces",
    "Search",
    "Storage",
    "Sync",
    "Events",
    "Indexing",
    "Notifications",
    "Sessions",
    "Builds",
    "Media",
    "Analytics",
    "Billing",
    "Exports",
    "Backups",
];
pub const COLUMNS: u32 = 48;
pub const GRID_X: u32 = 192;
pub const GRID_Y: u32 = 123;
pub const STEP_X: u32 = 13;
pub const STEP_Y: u32 = 33;
pub const BUTTON: Rect = Rect::new(852, 24, 140, 38);
pub const ADVANCE: &str = "Next sample";

#[derive(Clone, Copy)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    const fn new(x: u32, y: u32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    pub fn center(self) -> (u32, u32) {
        (self.x + self.width / 2, self.y + self.height / 2)
    }
}

#[derive(Clone, Copy)]
pub enum Label {
    Static(&'static str),
    Sample,
    Latency(u32),
    Requests(u32),
}

impl Label {
    pub fn value(self, sample: u32) -> String {
        match self {
            Self::Static(value) => value.into(),
            Self::Sample => format!("Sample {sample:04}"),
            Self::Latency(row) => format!("{} ms", 12 + load(row, sample) % 280),
            Self::Requests(row) => (100 + load(row, sample) % 9800).to_string(),
        }
    }
}

#[derive(Clone, Copy)]
pub enum Item {
    Text(Rect, Label, u32, u32),
    Block(Rect, u32),
    Cell(Rect, u32, u32),
    Button,
}

fn load(row: u32, time: u32) -> u32 {
    let mut n = time.wrapping_add(row.wrapping_mul(0x9e3779b9));
    n = (n ^ (n >> 16)).wrapping_mul(0x7feb352d);
    n = (n ^ (n >> 15)).wrapping_mul(0x846ca68b);
    n ^ (n >> 16)
}

pub fn level(row: u32, column: u32, sample: u32) -> usize {
    let time = sample + column;
    let group = (time + row % 4) / 4;
    ((load(row, group) % 5) + (load(row, time) % 4)) as usize
}

pub fn cell_rect(row: u32, column: u32) -> Rect {
    Rect::new(GRID_X + STEP_X * column, GRID_Y + STEP_Y * row, 11, 18)
}

pub fn layout() -> Vec<Item> {
    use Item::{Block, Button, Cell, Text};
    use Label::{Latency, Requests, Sample, Static};

    let mut items = vec![
        Block(Rect::new(32, 38, 6, 17), 0x35849c),
        Block(Rect::new(41, 30, 6, 25), ACCENT),
        Block(Rect::new(50, 34, 6, 21), 0x36a6a9),
        Text(Rect::new(71, 20, 300, 46), Static(TITLE), 26, INK),
        Text(Rect::new(724, 24, 128, 38), Sample, 15, SECONDARY),
        Button,
        Block(Rect::new(32, 82, 960, 1), 0x2a3748),
        Text(Rect::new(32, 86, 160, 28), Static("Service"), 13, SECONDARY),
        Text(
            Rect::new(GRID_X, 86, 300, 28),
            Static("Load over 48 samples"),
            13,
            SECONDARY,
        ),
        Text(Rect::new(844, 86, 82, 28), Static("P95"), 13, SECONDARY),
        Text(Rect::new(932, 86, 80, 28), Static("Req/s"), 13, SECONDARY),
        Block(Rect::new(32, 655, 960, 1), 0x2a3748),
        Text(
            Rect::new(32, 666, 330, 36),
            Static("16 services"),
            14,
            SECONDARY,
        ),
        Text(Rect::new(735, 666, 60, 36), Static("Low"), 13, SECONDARY),
        Text(Rect::new(961, 666, 62, 36), Static("High"), 13, SECONDARY),
    ];
    for (index, color) in SCALE.into_iter().enumerate() {
        items.push(Block(
            Rect::new(778 + index as u32 * 22, 677, 19, 14),
            color,
        ));
    }
    for (index, name) in SERVICES.into_iter().enumerate() {
        let row = index as u32;
        let y = GRID_Y + row * STEP_Y - 6;
        items.extend([
            Text(Rect::new(32, y, 155, 30), Static(name), 15, INK),
            Text(Rect::new(844, y, 82, 30), Latency(row), 14, INK),
            Text(Rect::new(932, y, 80, 30), Requests(row), 14, INK),
        ]);
        items.extend((0..COLUMNS).map(|col| Cell(cell_rect(row, col), row, col)));
    }
    items
}

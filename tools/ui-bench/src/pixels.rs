use anyhow::{ensure, Context, Result};
use fakeland::Image;
use scene::{COLUMNS, SCALE, SERVICES, STEP_X};

fn matches(pixel: [u8; 4], expected: u32) -> bool {
    let [_, red, green, blue] = expected.to_be_bytes();
    [red, green, blue]
        .into_iter()
        .zip(pixel)
        .all(|(a, b)| a.abs_diff(b) <= 5)
}

fn has_text(image: &Image, rect: scene::Rect, ink: u32) -> bool {
    (rect.y..rect.y + rect.height).any(|y| {
        (rect.x..rect.x + rect.width)
            .any(|x| image.pixel(x, y).is_some_and(|pixel| matches(pixel, ink)))
    })
}

pub fn verify(image: &Image, sample: u32) -> Result<()> {
    ensure!(
        image.width() == scene::WIDTH && image.height() == scene::HEIGHT,
        "wrong viewport"
    );
    for row in 0..SERVICES.len() as u32 {
        for column in 0..COLUMNS {
            let (x, y) = scene::cell_rect(row, column).center();
            let expected = SCALE[scene::level(row, column, sample)];
            let actual = image.pixel(x, y).context("cell outside viewport")?;
            ensure!(matches(actual, expected), "sample {sample}, cell ({row}, {column}) at ({x}, {y}) is {actual:?}, expected #{expected:06x}");
        }
    }
    for item in scene::layout() {
        match item {
            scene::Item::Text(rect, _, _, ink) => {
                ensure!(
                    has_text(image, rect, ink),
                    "missing text at ({}, {}), ink #{ink:06x}",
                    rect.x,
                    rect.y
                );
            }
            scene::Item::Block(rect, color) => {
                let (x, y) = rect.center();
                ensure!(
                    image.pixel(x, y).is_some_and(|p| matches(p, color)),
                    "missing block at ({x}, {y})"
                );
            }
            _ => {}
        }
    }
    let button = scene::BUTTON;
    ensure!(
        image
            .pixel(button.x + 9, button.center().1)
            .is_some_and(|p| matches(p, scene::ACCENT)),
        "missing button"
    );
    let label = scene::Rect {
        x: button.x + 10,
        y: button.y + 8,
        width: button.width - 20,
        height: button.height - 16,
    };
    ensure!(
        has_text(image, label, scene::BACKGROUND),
        "missing button label"
    );
    Ok(())
}

pub fn identify(strip: &Image, first: u32, last: u32) -> Result<u32> {
    let mut candidates = first..=last;
    let sample = candidates.find(|&sample| {
        (0..COLUMNS).all(|column| {
            let expected = SCALE[scene::level(0, column, sample)];
            strip
                .pixel(column * STEP_X + 5, 0)
                .is_some_and(|pixel| matches(pixel, expected))
        })
    });
    sample.with_context(|| format!("no matching grid in samples {first}..={last}"))
}

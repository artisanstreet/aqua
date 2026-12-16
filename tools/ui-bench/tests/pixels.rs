use fakeland::Image;
use scene::{level, COLUMNS, SCALE, STEP_X};
use ui_bench::pixels::identify;

fn strip(sample: u32) -> Image {
    let mut image = Image::new(COLUMNS * STEP_X, 1);
    for column in 0..COLUMNS {
        let [_, r, g, b] = SCALE[level(0, column, sample)].to_be_bytes();
        image.set_pixel(column * STEP_X + 5, 0, [r, g + 2, b, 255]);
    }
    image
}

#[test]
fn matches_a_later_sample_after_frames_are_coalesced() {
    let image = strip(137);
    assert_eq!(identify(&image, 20, 360).unwrap(), 137);
    assert!(identify(&image, 138, 360).is_err());
    assert!(identify(&image, 1, 136).is_err());
}

#[test]
fn rejects_incomplete_or_mixed_updates() {
    let mut image = strip(15);
    image.set_pixel(5 + STEP_X * (COLUMNS - 1), 0, [10, 20, 30, 255]);
    assert!(identify(&image, 0, 200).is_err());
    assert!(identify(&Image::new(3, 1), 0, 200).is_err());
}

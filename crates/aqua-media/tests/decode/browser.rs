use std::io::Cursor;
use std::num::NonZeroU32;

use aqua_media::decode::animation::AnimationLoops;
use aqua_media::decode::browser::{loops_from_repetitions, plan, Plan};
use aqua_media::decode::StillFormat;
use image::{ExtendedColorType, ImageEncoder};

fn png() -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(&[0; 16], 2, 2, ExtendedColorType::Rgba8)
        .unwrap();
    bytes.into_inner()
}

#[test]
fn the_browser_decodes_stills_it_supports_everywhere_and_rust_keeps_the_rest() {
    let avif = include_bytes!("../../../aqua-avif/tests/fixtures/quad.avif");
    let animated_avif = include_bytes!("../fixtures/motion.avif");
    assert_eq!(plan(&png()), Plan::Still(StillFormat::Png));
    assert_eq!(plan(avif), Plan::Still(StillFormat::Avif));
    assert_eq!(plan(animated_avif), Plan::Sequence);
    for bytes in [
        include_bytes!("../fixtures/motion.apng").as_slice(),
        include_bytes!("../fixtures/motion.webp"),
        include_bytes!("../fixtures/quad.heic"),
        b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"/>",
        b"GIF89a",
        b"not an image",
    ] {
        assert_eq!(plan(bytes), Plan::Rust);
    }
}

#[test]
fn browser_repetition_counts_become_play_counts() {
    assert_eq!(
        loops_from_repetitions(0.0),
        AnimationLoops::Count(NonZeroU32::MIN)
    );
    assert_eq!(
        loops_from_repetitions(2.0),
        AnimationLoops::Count(NonZeroU32::new(3).unwrap())
    );
    assert_eq!(
        loops_from_repetitions(f64::INFINITY),
        AnimationLoops::Infinite
    );
}

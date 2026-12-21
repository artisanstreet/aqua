use std::io::Cursor;
use std::num::NonZeroU32;

use aqua_media::decode::animation::AnimationLoops;
use aqua_media::decode::browser::{loops_from_repetitions, plan, FrameIndices, Plan};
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
    for bytes in [
        animated_avif.as_slice(),
        include_bytes!("../fixtures/motion.apng").as_slice(),
        include_bytes!("../fixtures/motion.webp"),
        b"GIF89a",
    ] {
        assert_eq!(plan(bytes), Plan::Sequence);
    }
    for bytes in [
        include_bytes!("../fixtures/quad.heic").as_slice(),
        b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"4\" height=\"4\"/>",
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

#[test]
fn browser_playback_skips_the_already_drawn_poster_only_on_the_first_play() {
    let frames = NonZeroU32::new(3).unwrap();
    let indices = |repeats| FrameIndices::after_poster(frames, loops_from_repetitions(repeats));
    assert_eq!(indices(0.0).collect::<Vec<_>>(), [1, 2]);
    let mut twice = indices(1.0);
    assert_eq!(twice.by_ref().collect::<Vec<_>>(), [1, 2, 0, 1, 2]);
    assert_eq!(twice.next(), None);
    assert_eq!(
        indices(f64::INFINITY).take(8).collect::<Vec<_>>(),
        [1, 2, 0, 1, 2, 0, 1, 2],
    );
}

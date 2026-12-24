use std::num::NonZeroU32;
use std::time::Duration;

use aqua_media::decode::animation::{
    decode_animation, decode_preview_gif, stored::Animation, AnimationBudget, AnimationFrame,
    AnimationLoops, DecodedAnimation,
};
use aqua_media::decode::{DecodedImage, MediaError};

fn frame(color: [u8; 4], milliseconds: u64) -> AnimationFrame {
    AnimationFrame {
        image: DecodedImage::from_rgba(1, 1, color.to_vec()).unwrap(),
        delay: Duration::from_millis(milliseconds),
    }
}

#[test]
fn timeline_handles_exact_boundaries_loops_skipped_frames_and_completion() {
    let animation = DecodedAnimation::new(
        vec![frame([255, 0, 0, 255], 20), frame([0, 255, 0, 255], 30)],
        AnimationLoops::Count(NonZeroU32::new(2).unwrap()),
    )
    .unwrap();
    let first = animation.sample(Duration::ZERO);
    assert_eq!(first.frame, 0);
    assert_eq!(first.next_frame_at, Some(Duration::from_millis(20)));
    assert_eq!(animation.sample(Duration::from_millis(20)).frame, 1);
    assert_eq!(animation.sample(Duration::from_millis(50)).frame, 0);
    assert_eq!(animation.sample(Duration::from_millis(91)).frame, 1);
    let complete = animation.sample(Duration::from_millis(100));
    assert_eq!(complete.frame, 1);
    assert!(complete.complete);
    assert_eq!(complete.next_frame_at, None);
    let looping = DecodedAnimation::new(
        vec![frame([255, 0, 0, 255], 20), frame([0, 255, 0, 255], 30)],
        AnimationLoops::Infinite,
    )
    .unwrap();
    assert_eq!(looping.sample(Duration::from_secs(1_000_000)).frame, 0);
    assert!(!looping.sample(Duration::from_secs(1_000_000)).complete);
}

#[test]
fn gif_and_webp_decoding_preserve_pixels_delays_and_enforce_retention_limits() {
    let mut encoded = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut encoded);
        encoder
            .set_repeat(image::codecs::gif::Repeat::Infinite)
            .unwrap();
        for color in [[255, 0, 0, 255], [0, 255, 0, 255]] {
            encoder
                .encode_frame(image::Frame::from_parts(
                    image::RgbaImage::from_pixel(2, 2, image::Rgba(color)),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(30, 1),
                ))
                .unwrap();
        }
    }
    let animation = decode_animation(&encoded, AnimationBudget::default()).unwrap();
    assert_eq!(animation.frames().len(), 2);
    assert_eq!(
        animation.frames()[0].image.pixel_at(0, 0),
        Some([255, 0, 0, 255])
    );
    assert_eq!(
        animation.frames()[1].image.pixel_at(0, 0),
        Some([0, 255, 0, 255])
    );
    assert_eq!(animation.frames()[0].delay, Duration::from_millis(30));
    assert!(matches!(
        decode_animation(
            &encoded,
            AnimationBudget {
                max_frames: 1,
                ..Default::default()
            }
        ),
        Err(MediaError::OverBudget)
    ));
    assert!(matches!(
        decode_animation(
            &encoded,
            AnimationBudget {
                max_bytes: 16,
                ..Default::default()
            }
        ),
        Err(MediaError::OverBudget)
    ));
    let mut encoded = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut encoded)
        .encode(&[17, 33, 65, 128], 1, 1, image::ExtendedColorType::Rgba8)
        .unwrap();
    let decoded = aqua_media::decode::decode_bytes(&encoded).unwrap();
    assert_eq!(decoded.pixel_at(0, 0), Some([17, 33, 65, 128]));
}

#[test]
fn shared_preview_frames_restore_every_pixel_and_deadline_inside_a_tight_budget() {
    let mut gif = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
        for index in 0..16 {
            let mut pixels = image::RgbaImage::from_pixel(67, 35, image::Rgba([18, 49, 83, 255]));
            pixels.put_pixel(index, index, image::Rgba([11, 99, 33, 255]));
            pixels.put_pixel(66, 34, image::Rgba([0, 0, 0, 0]));
            encoder
                .encode_frame(image::Frame::from_parts(
                    pixels,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(10 * index, 1),
                ))
                .unwrap();
        }
    }
    let original = decode_preview_gif(&gif, 256 * 1024).unwrap();
    let packed = Animation::preview(&gif, 48 * 1024).unwrap();
    assert_eq!(packed.frames().len(), original.frames().len());
    for (frame, expected) in packed.frames().iter().zip(original.frames()) {
        assert_eq!(
            frame.dimensions(),
            (expected.image.width(), expected.image.height())
        );
        assert_eq!(frame.delay, expected.delay);
        assert_eq!(frame.rgba().as_ref(), expected.image.pixels());
        assert_eq!(
            frame.is_opaque(),
            expected
                .image
                .pixels()
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| p[3] == 255)
        );
    }
    for ms in [0, 9, 10, 30, 375, 1199, 1200, 2401] {
        let time = Duration::from_millis(ms);
        assert_eq!(packed.sample(time), original.sample(time));
    }
    assert!(matches!(
        Animation::preview(&gif, packed.bytes() - 1),
        Err(MediaError::OverBudget)
    ));
}

#[test]
fn still_webp_decodes_as_a_single_frame() {
    let mut encoded = Vec::new();
    image::codecs::webp::WebPEncoder::new_lossless(&mut encoded)
        .encode(&[17, 33, 65, 255], 1, 1, image::ExtendedColorType::Rgba8)
        .unwrap();
    let animation = decode_animation(&encoded, AnimationBudget::default()).unwrap();
    assert_eq!(animation.frames().len(), 1);
    assert_eq!(
        animation.frames()[0].image.pixel_at(0, 0),
        Some([17, 33, 65, 255])
    );
}

const ONCE: AnimationLoops = AnimationLoops::Count(NonZeroU32::MIN);

fn sequences() -> [(&'static [u8], AnimationLoops); 3] {
    [
        (include_bytes!("../fixtures/motion.webp"), ONCE),
        (include_bytes!("../fixtures/motion.apng"), ONCE),
        (
            include_bytes!("../fixtures/motion.avif"),
            AnimationLoops::Infinite,
        ),
    ]
}

#[test]
fn preview_sequences_play_each_format_at_its_authored_cadence_and_loop_count() {
    for (bytes, loops) in sequences() {
        assert!(aqua_media::decode::animation::is_animated(bytes));
        let animation = Animation::preview(bytes, 1024 * 1024).unwrap();
        assert_eq!(animation.frames().len(), 3);
        assert_eq!(animation.loops(), loops);
        assert_eq!(animation.sample(Duration::from_millis(199)).frame, 0);
        assert_eq!(animation.sample(Duration::from_millis(200)).frame, 1);
        assert_ne!(animation.frames()[0].rgba(), animation.frames()[1].rgba());
        let replay = animation.sample(Duration::from_millis(600));
        match loops {
            AnimationLoops::Infinite => assert_eq!((replay.frame, replay.complete), (0, false)),
            AnimationLoops::Count(_) => assert_eq!((replay.frame, replay.complete), (2, true)),
        }
    }
}

fn gif_with(repeat: Option<image::codecs::gif::Repeat>, frames: usize) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        if let Some(repeat) = repeat {
            encoder.set_repeat(repeat).unwrap();
        }
        for index in 0..frames {
            encoder
                .encode_frame(image::Frame::from_parts(
                    image::RgbaImage::from_pixel(2, 2, image::Rgba([index as u8, 0, 0, 255])),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(40, 1),
                ))
                .unwrap();
        }
    }
    bytes
}

#[test]
fn gif_loop_extensions_count_repeats_after_the_first_play_like_browsers() {
    use image::codecs::gif::Repeat;
    for (repeat, expected) in [
        (None, ONCE),
        (Some(Repeat::Infinite), AnimationLoops::Infinite),
        (
            Some(Repeat::Finite(2)),
            AnimationLoops::Count(NonZeroU32::new(3).unwrap()),
        ),
    ] {
        let bytes = gif_with(repeat, 3);
        let animation = decode_animation(&bytes, AnimationBudget::default()).unwrap();
        assert_eq!(animation.loops(), expected, "{repeat:?}");
        assert_eq!(
            Animation::preview(&bytes, 1024 * 1024).unwrap().loops(),
            expected
        );
    }
}

#[test]
fn streams_stop_after_their_last_play_and_hold_the_final_frame() {
    use aqua_media::decode::animation::stream::Preview;
    use image::codecs::gif::Repeat;
    let bytes = gif_with(Some(Repeat::Finite(1)), 3);
    let Preview::Streaming(stream) = Preview::open(bytes.into()).unwrap() else {
        panic!("expected a stream")
    };
    let reds: Vec<u8> = stream
        .playback()
        .map(|frame| frame.unwrap().image.pixel_at(0, 0).unwrap()[0])
        .collect();
    assert_eq!(reds, [1, 2, 0, 1, 2]);
}

#[test]
fn gif_playback_crosses_the_old_frame_limit_and_restarts_from_the_poster() {
    use aqua_media::decode::animation::stream::Preview;
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        encoder
            .set_repeat(image::codecs::gif::Repeat::Infinite)
            .unwrap();
        for index in 0..515 {
            let color = if index == 514 { 255 } else { 0 };
            encoder
                .encode_frame(image::Frame::from_parts(
                    image::RgbaImage::from_pixel(16, 16, image::Rgba([color, 0, 0, 255])),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(70, 1),
                ))
                .unwrap();
        }
    }
    let budget = bytes.len() as u64 + 8192;
    let Preview::Streaming(gif) = Preview::open(bytes.into()).unwrap() else {
        panic!("expected a stream")
    };
    assert!(gif.bytes() < budget);
    let mut frames = gif.playback();
    let last = frames.nth(513).unwrap().unwrap();
    assert_eq!(last.image.pixels()[0], 255);
    assert_eq!(last.delay, Duration::from_millis(70));
    assert_eq!(
        frames.next().unwrap().unwrap().image.pixels(),
        gif.poster().pixels()
    );
}

#[test]
fn streaming_previews_advance_and_loop_as_each_animated_container_declares() {
    use aqua_media::decode::animation::stream::Preview;
    for (bytes, loops) in sequences() {
        let Preview::Streaming(stream) = Preview::open(bytes.into()).unwrap() else {
            panic!("expected a stream")
        };
        assert_eq!(stream.loops(), loops);
        let expected = decode_animation(bytes, AnimationBudget::default()).unwrap();
        let played: Vec<_> = stream.playback().take(7).collect();
        let length = match loops {
            AnimationLoops::Infinite => 7,
            AnimationLoops::Count(_) => 2,
        };
        assert_eq!(played.len(), length);
        for (frame, reference) in played
            .into_iter()
            .zip(expected.frames().iter().cycle().skip(1))
        {
            let frame = frame.unwrap();
            assert_eq!(frame.image.pixels(), reference.image.pixels());
            assert_eq!(frame.delay, reference.delay);
        }
    }
}

#[test]
fn whole_frames_and_shared_rgba_share_arc_buffers_without_copying() {
    use std::sync::Arc;

    let raw: Arc<[u8]> = Arc::from([10, 20, 30, 255, 40, 50, 60, 255]);
    let image = DecodedImage::from_shared_rgba(2, 1, Arc::clone(&raw)).unwrap();
    assert!(Arc::ptr_eq(&raw, &image.shared_pixels()));
    assert!(matches!(
        DecodedImage::from_shared_rgba(2, 1, Arc::from([0; 4])),
        Err(MediaError::Decode(_))
    ));
    assert!(matches!(
        DecodedImage::from_shared_rgba(0, 1, Arc::from([])),
        Err(MediaError::Decode(_))
    ));

    let animation = Animation::from(
        DecodedAnimation::new(
            vec![AnimationFrame {
                image,
                delay: Duration::from_millis(16),
            }],
            AnimationLoops::Infinite,
        )
        .unwrap(),
    );
    let first = animation.frames()[0].rgba();
    let second = animation.frames()[0].rgba();
    assert!(Arc::ptr_eq(&raw, &first));
    assert!(Arc::ptr_eq(&first, &second));
    assert!(Arc::ptr_eq(&raw, &animation.first().shared_pixels()));
}

#[test]
fn sub_pixel_budgets_return_over_budget_before_decoding() {
    let avif = include_bytes!("../fixtures/motion.avif");
    for max_bytes in 0..=3 {
        assert!(
            matches!(
                decode_animation(
                    avif,
                    AnimationBudget {
                        max_bytes,
                        ..Default::default()
                    }
                ),
                Err(MediaError::OverBudget)
            ),
            "decode_animation should reject max_bytes={max_bytes}"
        );
        assert!(
            matches!(
                decode_preview_gif(avif, max_bytes),
                Err(MediaError::OverBudget)
            ),
            "decode_preview_gif should reject max_bytes={max_bytes}"
        );
        assert!(
            matches!(
                Animation::preview(avif, max_bytes),
                Err(MediaError::OverBudget)
            ),
            "Animation::preview should reject max_bytes={max_bytes}"
        );
        assert!(
            matches!(
                aqua_media::decode::animation::frame_stream(avif, max_bytes),
                Err(MediaError::OverBudget)
            ),
            "frame_stream should reject max_bytes={max_bytes}"
        );
    }
}

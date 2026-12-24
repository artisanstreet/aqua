use std::sync::Arc;
use std::time::{Duration, Instant};

use aqua::{ImageAssetBudget, ImageAssets, ImageStatus};
use aqua_core::ImageRef;
use aqua_media::decode::{decode_svg, DecodedImage};

fn wait(handle: &aqua::ImageHandle) -> ImageStatus {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let status = handle.status();
        if status != ImageStatus::Pending {
            return status;
        }
        assert!(Instant::now() < deadline);
        std::thread::yield_now();
    }
}

#[test]
fn weak_lease_tracks_view_lifetime_cancellation_and_reused_generation() {
    let assets = ImageAssets::new(ImageAssetBudget {
        images: 1,
        ..Default::default()
    });
    let image = DecodedImage::from_rgba(2, 1, vec![255; 8]).unwrap();
    let handle = assets.insert(image.clone()).unwrap();
    let old_id = handle.id();
    let weak = handle.downgrade();
    let view: ImageRef = handle.clone().into();
    drop(handle);
    assert_eq!(weak.upgrade().unwrap().decoded_bytes(), Some(8));
    drop(view);
    assert!(weak.upgrade().is_none());
    let next = assets.insert(image).unwrap();
    assert_eq!(old_id.raw().index, next.id().raw().index);
    assert_ne!(old_id.raw().generation, next.id().raw().generation);
    assert!(weak.upgrade().is_none());
    let next_weak = next.downgrade();
    next.cancel();
    assert!(next_weak.upgrade().is_none());
    assert_eq!(next.decoded_bytes(), None);
}

#[test]
fn decoded_bytes_count_all_animation_frames() {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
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
    let assets = ImageAssets::default();
    let image = assets.decode(Arc::<[u8]>::from(bytes)).unwrap();
    assert!(matches!(wait(&image), ImageStatus::Ready { .. }));
    assert_eq!(image.decoded_bytes(), Some(32));
}

#[test]
fn svg_decode_uses_supersampled_dimensions_and_enforces_budget() {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="2.25" height="1.5"><rect width="3" height="2" fill="#ff0000"/></svg>"##;
    let image = decode_svg(svg, 60).unwrap();
    assert_eq!((image.width(), image.height()), (4, 3));
    assert_eq!(image.pixel_at(0, 0), Some([255, 0, 0, 255]));
    assert!(decode_svg(svg, 59).is_err());
    let assets = ImageAssets::default();
    let image = assets.decode(Arc::<[u8]>::from(svg.as_slice())).unwrap();
    assert_eq!(
        wait(&image),
        ImageStatus::Ready {
            width: 4,
            height: 3
        }
    );
    assert_eq!(image.decoded_bytes(), Some(48));
}

#[test]
fn preview_keeps_stills_wider_than_1920_and_plays_long_gifs_within_budget() {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
        1921,
        1,
        image::Rgba([1, 2, 3, 255]),
    ))
    .write_to(&mut png, image::ImageFormat::Png)
    .unwrap();
    let assets = ImageAssets::default();
    let image = assets
        .decode_preview(Arc::<[u8]>::from(png.into_inner()))
        .unwrap();
    assert_eq!(
        wait(&image),
        ImageStatus::Ready {
            width: 1921,
            height: 1
        }
    );
    assert_eq!(image.decoded_bytes(), Some(1921 * 4));

    let mut gif = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
        for _ in 0..188 {
            encoder
                .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                    1,
                    1,
                    image::Rgba([0, 0, 0, 255]),
                )))
                .unwrap();
        }
    }
    let clip = aqua_media::decode::animation::stored::Animation::preview(&gif, 1024).unwrap();
    assert_eq!(clip.sample(Duration::from_millis(100)).frame, 1);
    let image = assets.decode_preview(Arc::<[u8]>::from(gif)).unwrap();
    assert!(matches!(wait(&image), ImageStatus::Ready { .. }));
}

#[test]
fn preview_gif_keeps_authored_delay_and_loop_count() {
    use aqua_media::decode::animation::{decode_preview_gif, AnimationLoops};
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        encoder
            .set_repeat(image::codecs::gif::Repeat::Finite(1))
            .unwrap();
        for delay in [0, 20] {
            encoder
                .encode_frame(image::Frame::from_parts(
                    image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255])),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(delay, 1),
                ))
                .unwrap();
        }
    }
    let animation = decode_preview_gif(&bytes, 64).unwrap();
    assert_eq!(
        animation.loops(),
        AnimationLoops::Count(std::num::NonZeroU32::new(2).unwrap())
    );
    assert_eq!(animation.frames()[0].delay, Duration::ZERO);
    assert_eq!(animation.frames()[1].delay, Duration::from_millis(20));
}

#[test]
fn animated_previews_share_unchanged_pixels_within_the_image_budget() {
    let mut gif = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut gif);
        for x in 0..12 {
            let mut frame = image::RgbaImage::from_pixel(257, 129, image::Rgba([20, 30, 40, 255]));
            frame.put_pixel(x, 128, image::Rgba([100, 200, 10, 255]));
            encoder
                .encode_frame(image::Frame::from_parts(
                    frame,
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(30, 1),
                ))
                .unwrap();
        }
    }
    let budget = ImageAssetBudget {
        decoded_bytes: 512 * 1024,
        ..ImageAssetBudget::editor()
    };
    let assets = ImageAssets::new(budget);
    let preview = assets.decode_preview(Arc::<[u8]>::from(gif)).unwrap();
    assert_eq!(
        wait(&preview),
        ImageStatus::Ready {
            width: 257,
            height: 129
        }
    );
    let retained = preview.decoded_bytes().unwrap();
    assert!(retained > 0 && retained < budget.decoded_bytes);
    assert_eq!(assets.stats().decoded_bytes, retained);
    drop(preview);
    assert_eq!(assets.stats().decoded_bytes, 0);
}

#[test]
fn animation_reserve_cannot_be_consumed_by_stills_and_returns_on_release() {
    let assets = ImageAssets::new(ImageAssetBudget {
        decoded_bytes: 4,
        animation_reserve: 64 * 1024,
        ..Default::default()
    });
    let still = || DecodedImage::from_rgba(1, 1, vec![255; 4]).unwrap();
    let first = assets.insert(still()).unwrap();
    assert!(assets.insert(still()).is_err());
    let bytes = include_bytes!("../../aqua-media/tests/fixtures/motion.webp");
    let clip = assets
        .decode_preview(Arc::<[u8]>::from(bytes.as_slice()))
        .unwrap();
    assert!(matches!(wait(&clip), ImageStatus::Ready { .. }));
    assert!(clip.is_animated());
    assert!(assets.insert(still()).is_err());
    drop(first);
    let next = assets.insert(still()).unwrap();
    drop(clip);
    assert_eq!(assets.stats().decoded_bytes, 4);
    drop(next);
    assert_eq!(assets.stats().decoded_bytes, 0);
}

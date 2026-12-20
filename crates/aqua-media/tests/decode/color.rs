use std::io::Cursor;

use aqua_media::decode::animation::{decode_animation, AnimationBudget};
use aqua_media::decode::{decode_bytes, decode_still, decode_still_in, ColorSpace, Detail};
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder};

const P3_OF_SRGB_RED: [u8; 3] = [234, 51, 35];
const SRGB_RED: [u8; 3] = [255, 0, 0];
const AVIF_P3_CODED: &[u8] = include_bytes!("../../../aqua-avif/tests/fixtures/p3-nclx.avif");
const AVIF_P3_ICC: &[u8] = include_bytes!("../../../aqua-avif/tests/fixtures/p3-icc.avif");
const AVIF_P3_DEEP: &[u8] = include_bytes!("../../../aqua-avif/tests/fixtures/p3-deep.avif");
const AVIF_PQ: &[u8] = include_bytes!("../../../aqua-avif/tests/fixtures/pq.avif");
const HEIC_P3_ICC: &[u8] = include_bytes!("../fixtures/p3.heic");
const HEIC_P3_DEEP: &[u8] = include_bytes!("../fixtures/p3-deep.heic");
const BUDGET: u64 = 64 * 1024 * 1024;

fn display_p3() -> Vec<u8> {
    moxcms::ColorProfile::new_display_p3().encode().unwrap()
}

fn png(pixels: &[u8], color: ExtendedColorType, icc: Option<Vec<u8>>) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    let mut encoder = PngEncoder::new(&mut bytes);
    if let Some(icc) = icc {
        encoder.set_icc_profile(icc).unwrap();
    }
    encoder.write_image(pixels, 4, 4, color).unwrap();
    bytes.into_inner()
}

fn flat(color: [u8; 3]) -> Vec<u8> {
    color.repeat(16)
}

fn close(actual: [u8; 4], expected: [u8; 3], tolerance: u8) -> bool {
    actual[..3]
        .iter()
        .zip(expected)
        .all(|(actual, expected)| actual.abs_diff(expected) <= tolerance)
}

fn center(bytes: &[u8]) -> [u8; 4] {
    let image = decode_still(bytes, Detail::STANDARD, BUDGET).unwrap().image;
    image
        .pixel_at(image.width() / 2, image.height() / 2)
        .unwrap()
}

#[test]
fn an_embedded_display_p3_profile_is_converted_to_srgb() {
    let bytes = png(
        &flat(P3_OF_SRGB_RED),
        ExtendedColorType::Rgb8,
        Some(display_p3()),
    );
    let actual = center(&bytes);
    assert!(close(actual, SRGB_RED, 2), "{actual:?}");
    let whole = decode_bytes(&bytes).unwrap().pixel_at(0, 0).unwrap();
    assert!(close(whole, SRGB_RED, 2), "{whole:?}");
}

#[test]
fn a_display_p3_target_keeps_colours_srgb_cannot_show() {
    let bytes = png(
        &flat([255, 0, 0]),
        ExtendedColorType::Rgb8,
        Some(display_p3()),
    );
    let still = decode_still_in(&bytes, Detail::STANDARD, BUDGET, ColorSpace::DisplayP3).unwrap();
    assert_eq!(still.image.color_space(), ColorSpace::DisplayP3);
    assert!(close(still.image.pixel_at(1, 1).unwrap(), [255, 0, 0], 1));
    let untagged = png(&flat(SRGB_RED), ExtendedColorType::Rgb8, None);
    let widened =
        decode_still_in(&untagged, Detail::STANDARD, BUDGET, ColorSpace::DisplayP3).unwrap();
    let actual = widened.image.pixel_at(1, 1).unwrap();
    assert!(close(actual, P3_OF_SRGB_RED, 2), "{actual:?}");
}

#[test]
fn images_without_a_profile_are_left_as_srgb() {
    let bytes = png(&flat(P3_OF_SRGB_RED), ExtendedColorType::Rgb8, None);
    assert!(close(center(&bytes), P3_OF_SRGB_RED, 0));
}

#[test]
fn an_unreadable_profile_is_treated_as_srgb() {
    let bytes = png(
        &flat(P3_OF_SRGB_RED),
        ExtendedColorType::Rgb8,
        Some(b"not an icc profile".to_vec()),
    );
    assert!(close(center(&bytes), P3_OF_SRGB_RED, 0));
}

#[test]
fn a_gray_profile_maps_linear_gray_to_srgb() {
    let linear = moxcms::ColorProfile::new_gray_with_gamma(1.0)
        .encode()
        .unwrap();
    let bytes = png(&[128; 16], ExtendedColorType::L8, Some(linear));
    let actual = center(&bytes);
    assert!(close(actual, [188, 188, 188], 2), "{actual:?}");
}

#[test]
fn sixteen_bit_sources_are_converted_before_narrowing() {
    let deep: Vec<u8> = flat(P3_OF_SRGB_RED)
        .into_iter()
        .flat_map(|sample| (u16::from(sample) * 257).to_be_bytes())
        .collect();
    let bytes = png(&deep, ExtendedColorType::Rgb16, Some(display_p3()));
    let actual = center(&bytes);
    assert!(close(actual, SRGB_RED, 2), "{actual:?}");
}

#[test]
fn animation_frames_honour_the_embedded_profile() {
    let mut bytes = Cursor::new(Vec::new());
    let mut encoder = image::codecs::png::PngEncoder::new(&mut bytes);
    encoder.set_icc_profile(display_p3()).unwrap();
    encoder
        .write_image(&flat(P3_OF_SRGB_RED), 4, 4, ExtendedColorType::Rgb8)
        .unwrap();
    let animation = decode_animation(bytes.get_ref(), AnimationBudget::default()).unwrap();
    let frame = animation.frames()[0].image.pixel_at(2, 2).unwrap();
    assert!(close(frame, SRGB_RED, 2), "{frame:?}");
}

#[test]
fn avif_colour_properties_are_converted_to_srgb() {
    for (name, bytes) in [
        ("nclx", AVIF_P3_CODED),
        ("icc", AVIF_P3_ICC),
        ("ten-bit", AVIF_P3_DEEP),
    ] {
        let actual = center(bytes);
        assert!(close(actual, SRGB_RED, 10), "{name}: {actual:?}");
    }
}

#[test]
fn heic_colour_properties_are_converted_to_srgb() {
    for (name, bytes) in [("icc", HEIC_P3_ICC), ("ten-bit nclx", HEIC_P3_DEEP)] {
        let actual = center(bytes);
        assert!(close(actual, SRGB_RED, 20), "{name}: {actual:?}");
    }
}

#[test]
fn pq_reference_white_is_tone_mapped_to_near_white() {
    let actual = center(AVIF_PQ);
    assert!(
        actual[..3]
            .iter()
            .all(|channel| (230..=250).contains(channel)),
        "{actual:?}"
    );
}

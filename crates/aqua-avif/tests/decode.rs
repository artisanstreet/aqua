use aqua_avif::{decode, dimensions, AvifError, Cicp, Color, Rgba, Samples};

const QUAD: &[u8] = include_bytes!("fixtures/quad.avif");
const QUAD_ALPHA: &[u8] = include_bytes!("fixtures/quad-alpha.avif");
const QUAD_DEEP: &[u8] = include_bytes!("fixtures/quad-444.avif");

#[test]
fn animated_avif_reports_dimensions_before_the_browser_allocates_a_frame() {
    for bytes in [
        include_bytes!("fixtures/loop-twice.avif").as_slice(),
        include_bytes!("fixtures/motion-alpha.avif"),
    ] {
        let size = dimensions(bytes).unwrap();
        let (_, mut frames) = aqua_avif::sequence(bytes, 1024, 10).unwrap();
        let (first, _) = frames.next().unwrap().unwrap();
        assert_eq!(size, (first.width, first.height));
    }
}

fn pixel(image: &Rgba, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * image.width + x) * 4) as usize;
    match &image.samples {
        Samples::Eight(pixels) => pixels[at..at + 4].try_into().unwrap(),
        Samples::Sixteen(pixels) => {
            std::array::from_fn(|channel| (pixels[at + channel] as f32 / 257.0).round() as u8)
        }
    }
}

fn close(actual: [u8; 4], expected: [u8; 4]) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(actual, expected)| actual.abs_diff(expected) <= 6)
}

fn assert_quadrants(image: &Rgba, alpha: u8) {
    assert_eq!((image.width, image.height), (64, 48));
    for (x, y, color) in [
        (16, 12, [220, 40, 30]),
        (48, 12, [30, 180, 60]),
        (16, 36, [40, 70, 210]),
        (48, 36, [240, 240, 240]),
    ] {
        let expected = [color[0], color[1], color[2], alpha];
        let actual = pixel(image, x, y);
        assert!(
            close(actual, expected),
            "{actual:?} != {expected:?} at {x},{y}"
        );
    }
}

#[test]
fn subsampled_eight_bit_colors_survive_the_matrix() {
    assert_quadrants(&decode(QUAD, u64::MAX).unwrap(), 255);
}

#[test]
fn ten_bit_full_chroma_keeps_sixteen_bit_samples() {
    let image = decode(QUAD_DEEP, u64::MAX).unwrap();
    assert!(matches!(image.samples, Samples::Sixteen(_)));
    assert_quadrants(&image, 255);
}

#[test]
fn ten_bit_samples_keep_more_than_eight_bits_of_precision() {
    let image = decode(include_bytes!("fixtures/p3-deep.avif"), u64::MAX).unwrap();
    let Samples::Sixteen(pixels) = &image.samples else {
        panic!("a ten-bit picture decoded to eight-bit samples");
    };
    assert!(pixels[..3].iter().any(|sample| sample % 257 != 0));
}

#[test]
fn the_container_colour_property_describes_the_picture() {
    let coded = decode(include_bytes!("fixtures/p3-nclx.avif"), u64::MAX).unwrap();
    assert_eq!(
        coded.color,
        Color::Coded(Cicp {
            primaries: 12,
            transfer: 13
        })
    );
    let icc = decode(include_bytes!("fixtures/p3-icc.avif"), u64::MAX).unwrap();
    assert!(matches!(&icc.color, Color::Icc(profile) if profile.len() == 536));
    let hdr = decode(include_bytes!("fixtures/pq.avif"), u64::MAX).unwrap();
    assert_eq!(
        hdr.color,
        Color::Coded(Cicp {
            primaries: 9,
            transfer: 16
        })
    );
}

#[test]
fn the_alpha_item_becomes_straight_alpha() {
    assert_quadrants(&decode(QUAD_ALPHA, u64::MAX).unwrap(), 128);
}

#[test]
fn the_pixel_cap_refuses_before_decoding() {
    assert_eq!(dimensions(QUAD), Ok((64, 48)));
    assert_eq!(
        decode(QUAD, 64 * 48 - 1),
        Err(AvifError::TooManyPixels(64 * 48))
    );
}

#[test]
fn truncated_files_fail_without_panicking() {
    for length in [0, 16, QUAD.len() / 2, QUAD.len() - 8] {
        assert!(decode(&QUAD[..length], u64::MAX).is_err());
    }
}

#[test]
fn sequence_pairs_each_color_sample_with_its_alpha_track() {
    let bytes = include_bytes!("fixtures/motion-alpha.avif");
    let frames = aqua_avif::sequence(bytes, 1024, 3)
        .unwrap()
        .1
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(frames.len(), 3);
    for (image, delay) in frames {
        assert_eq!(delay, std::time::Duration::from_millis(200));
        assert!((120..=135).contains(&pixel(&image, 4, 4)[3]));
    }
}

#[test]
fn sequence_rejects_zero_pixel_limit_without_decoding() {
    let bytes = include_bytes!("fixtures/motion-alpha.avif");
    assert!(aqua_avif::sequence(bytes, 1, 10)
        .and_then(|(_, mut frames)| frames.next().transpose())
        .is_err());
    assert_eq!(
        aqua_avif::sequence(bytes, 0, 10).map(|_| ()),
        Err(AvifError::TooManyPixels(0))
    );
}

#[test]
fn sequences_report_how_many_times_their_edit_list_plays() {
    let (loops, _) =
        aqua_avif::sequence(include_bytes!("fixtures/loop-twice.avif"), 1024, 10).unwrap();
    assert_eq!(
        loops,
        aqua_avif::Loops::Times(std::num::NonZeroU64::new(2).unwrap())
    );
    let (loops, _) =
        aqua_avif::sequence(include_bytes!("fixtures/motion-alpha.avif"), 1024, 10).unwrap();
    assert_eq!(loops, aqua_avif::Loops::Forever);
}

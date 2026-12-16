use aqua::images::{ImageAssetBudget, ImageAssetError, MonochromeImage};
use aqua::{px, ui, ImageAssets, Instant, ManagedUiApp, Style, UiApp};
use aqua_text::{SharedFonts, SharedRuns};

const INK: [u8; 4] = [130, 20, 220, 17];

fn image() -> MonochromeImage {
    MonochromeImage::from_fn(5, 3, INK, |x, y| x == 2 * y).unwrap()
}

fn managed(assets: &ImageAssets) -> ManagedUiApp {
    let handle = assets.insert_monochrome(image()).unwrap();
    let mut ui = UiApp::new(SharedFonts::new(), SharedRuns::new());
    ui.mount(|_| {
        ui::Media::new(handle)
            .style(Style::new().width(px(5.0)).height(px(3.0)))
            .build()
    })
    .unwrap();
    ui.set_viewport(5.0, 3.0, 1.0);
    crate::support::frame(&mut ui, Instant::ZERO);
    ManagedUiApp::new(ui, assets.clone())
}

#[test]
fn partial_bytes_cross_rows_and_expand_to_straight_rgba_on_demand() {
    let mask = image();
    let mut expected = vec![0; 60];
    for index in [0, 7, 14] {
        expected[index * 4..index * 4 + 4].copy_from_slice(&INK);
    }
    for (index, pixel) in expected.as_chunks::<4>().0.iter().enumerate() {
        assert_eq!(
            mask.pixel_at(index as u32 % 5, index as u32 / 5).unwrap(),
            *pixel
        );
    }
    assert_eq!(mask.pixel_at(5, 0), None);
    assert_eq!(mask.pixel_at(0, 3), None);
    let assets = ImageAssets::new(ImageAssetBudget {
        decoded_bytes: 2,
        gpu_bytes: 60,
        ..ImageAssetBudget::default()
    });
    let mut app = managed(&assets);
    let frames = app.synchronize_images(Instant::ZERO).unwrap();
    assert_eq!(frames[0].rgba.as_ref(), expected);
    assert_eq!(app.gpu_image_bytes(), 60);
    assert!(matches!(
        assets.insert_monochrome(image()),
        Err(ImageAssetError::OverBudget)
    ));
    drop(app);
    assert_eq!(assets.stats().decoded_bytes, 0);
}

#[test]
fn packed_bytes_do_not_discount_the_gpu_upload() {
    let assets = ImageAssets::new(ImageAssetBudget {
        decoded_bytes: 2,
        gpu_bytes: 59,
        ..ImageAssetBudget::default()
    });
    let mut app = managed(&assets);
    assert!(matches!(
        app.synchronize_images(Instant::ZERO),
        Err(ImageAssetError::OverBudget)
    ));
    assert_eq!(app.gpu_image_bytes(), 0);
}

#[test]
fn byte_aligned_monochrome_mask_expands_into_single_arc_with_exact_pixels() {
    let mask = MonochromeImage::from_fn(8, 2, INK, |x, y| (x + y) % 2 == 0).unwrap();
    let mut expected = Vec::with_capacity(8 * 2 * 4);
    for y in 0..2 {
        for x in 0..8 {
            expected.extend_from_slice(&mask.pixel_at(x, y).unwrap());
        }
    }
    let assets = ImageAssets::default();
    let handle = assets.insert_monochrome(mask).unwrap();
    let mut ui = UiApp::new(SharedFonts::new(), SharedRuns::new());
    ui.mount(|_| {
        ui::Media::new(handle)
            .style(Style::new().width(px(8.0)).height(px(2.0)))
            .build()
    })
    .unwrap();
    ui.set_viewport(8.0, 2.0, 1.0);
    crate::support::frame(&mut ui, Instant::ZERO);
    let mut app = ManagedUiApp::new(ui, assets);
    let frames = app.synchronize_images(Instant::ZERO).unwrap();
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0].rgba.as_ref(), expected.as_slice());
}

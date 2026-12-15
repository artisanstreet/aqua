use std::sync::Arc;
use std::time::{Duration, Instant};

use aqua::{ImageAssetBudget, ImageAssetError, ImageAssets, ImageStatus};
use aqua_core::ImageRef;
use aqua_media::decode::DecodedImage;

fn image() -> DecodedImage {
    DecodedImage::from_rgba(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 255]).unwrap()
}

#[test]
fn leases_retain_decoded_data_until_last_reference_and_generations_reject_stale_ids() {
    let assets = ImageAssets::new(ImageAssetBudget {
        decoded_bytes: 8,
        images: 1,
        ..Default::default()
    });
    let first = assets.insert(image()).unwrap();
    assert_eq!(first.is_opaque(), Some(true));
    let previous = first.id();
    let lease: ImageRef = first.clone().into();
    drop(first);
    assert_eq!(assets.stats().decoded_bytes, 8);
    assert!(matches!(
        assets.insert(image()),
        Err(ImageAssetError::OverBudget)
    ));
    drop(lease);
    assert_eq!(assets.stats().decoded_bytes, 0);
    let next = assets
        .insert(DecodedImage::from_rgba(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 254]).unwrap())
        .unwrap();
    assert_eq!(next.is_opaque(), Some(false));
    assert_eq!(next.id().raw().index, previous.raw().index);
    assert_ne!(next.id().raw().generation, previous.raw().generation);
    let other = ImageAssets::default().insert(image()).unwrap();
    assert_ne!(other.id(), next.id());
    next.cancel();
    assert_eq!(next.status(), ImageStatus::Cancelled);
    assert_eq!(next.is_opaque(), None);
    assert_eq!(assets.stats().images, 0);
}

#[test]
fn opacity_includes_transparency_after_the_first_frame() {
    for last_alpha in [0, 255] {
        let mut bytes = Vec::new();
        {
            let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
            for color in [[255, 0, 0, 255], [0, 255, 0, last_alpha]] {
                encoder
                    .encode_frame(image::Frame::new(image::RgbaImage::from_pixel(
                        2,
                        2,
                        image::Rgba(color),
                    )))
                    .unwrap();
            }
        }
        let assets = ImageAssets::default();
        let (ready, done) = std::sync::mpsc::channel();
        let _subscription = assets.subscribe(Arc::new(move || {
            ready.send(()).unwrap();
        }));
        let handle = assets.decode_preview(bytes).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while handle.status() == ImageStatus::Pending {
            done.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap();
        }
        assert_eq!(handle.is_opaque(), Some(last_alpha == 255));
    }
}

#[test]
fn async_cancellation_cannot_publish_into_reused_generation_and_errors_release_admission() {
    let assets = ImageAssets::new(ImageAssetBudget {
        images: 1,
        workers: 1,
        pending_bytes: 1024,
        ..Default::default()
    });
    let invalid = assets.decode(Arc::<[u8]>::from([1, 2, 3, 4])).unwrap();
    let previous = invalid.id();
    invalid.cancel();
    let next = assets.insert(image()).unwrap();
    assert_eq!(next.id().raw().index, previous.raw().index);
    let deadline = Instant::now() + Duration::from_secs(5);
    while assets.stats().workers > 0 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        next.status(),
        ImageStatus::Ready {
            width: 2,
            height: 1
        }
    );
    assert_eq!(assets.stats().pending_bytes, 0);
    assert_eq!(assets.stats().decoded_bytes, 8);
    next.cancel();
    let malformed = assets.decode(Arc::<[u8]>::from([1, 2, 3, 4])).unwrap();
    while matches!(malformed.status(), ImageStatus::Pending) {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(matches!(
        malformed.status(),
        ImageStatus::Failed(ImageAssetError::Decode(_))
    ));
    assert!(matches!(
        assets.decode(Arc::<[u8]>::from(vec![0; 1025])),
        Err(ImageAssetError::OverBudget)
    ));
    assert_eq!(assets.stats().workers, 0);
    assert_eq!(assets.stats().pending_bytes, 0);
}

#[test]
fn status_notifications_publish_on_owner_thread_and_disposed_scopes_ignore_late_updates() {
    let assets = ImageAssets::default();
    let runtime = aqua_reactive::Runtime::new();
    let scope = runtime.create_scope();
    let handle = assets.insert(image()).unwrap();
    let status = assets.status(&scope, &handle);
    assert_eq!(
        status.get(),
        ImageStatus::Ready {
            width: 2,
            height: 1
        }
    );
    handle.cancel();
    assets.flush_notifications();
    assert_eq!(status.get(), ImageStatus::Cancelled);
    scope.dispose();
    let _next = assets.insert(image()).unwrap();
    assets.flush_notifications();
    assert!(!status.is_live());
}

#[test]
fn canonical_context_image_lease_disposes_with_the_headless_application() {
    let retained = std::cell::RefCell::new(None);
    aqua::App::new()
        .config(aqua::Config::default().headless(true))
        .run(|context| {
            let assets = context.images();
            let image = assets.insert(image()).unwrap();
            *retained.borrow_mut() = Some(assets);
            aqua::ui::Media::new(image)
                .style(
                    aqua::Style::new()
                        .width(aqua::px(32.0))
                        .height(aqua::px(16.0)),
                )
                .build()
        })
        .unwrap();
    assert_eq!(retained.borrow().as_ref().unwrap().stats().decoded_bytes, 0);
}

#[test]
fn batches_queue_within_byte_budget_and_cancel_without_exceeding_worker_limit() {
    let assets = ImageAssets::new(ImageAssetBudget {
        workers: 1,
        images: 128,
        pending_bytes: 512,
        ..Default::default()
    });
    let mut handles = Vec::new();
    for _ in 0..100 {
        handles.push(assets.decode(Arc::<[u8]>::from([1, 2, 3, 4])).unwrap());
        assert!(assets.stats().workers <= 1);
        assert!(assets.stats().pending_bytes <= 512);
    }
    for handle in handles.iter().step_by(2) {
        handle.cancel();
    }
    let timeout = Instant::now() + Duration::from_secs(5);
    while assets.stats().workers > 0 {
        assert!(Instant::now() < timeout);
        std::thread::sleep(Duration::from_millis(1));
    }
    for (index, handle) in handles.iter().enumerate() {
        if index % 2 == 0 {
            assert_eq!(handle.status(), ImageStatus::Cancelled);
        } else {
            assert!(matches!(
                handle.status(),
                ImageStatus::Failed(ImageAssetError::Decode(_))
            ));
        }
    }
    assert_eq!(assets.stats().pending_bytes, 0);
    drop(handles);
    assert_eq!(assets.stats().images, 0);
}

#[test]
fn shared_assets_notify_each_live_subscriber_and_remove_closed_hosts() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let assets = ImageAssets::default();
    let first = Arc::new(AtomicUsize::new(0));
    let second = Arc::new(AtomicUsize::new(0));
    let count = first.clone();
    let a = assets.subscribe(Arc::new(move || {
        count.fetch_add(1, Ordering::Relaxed);
    }));
    let count = second.clone();
    let b = assets.subscribe(Arc::new(move || {
        count.fetch_add(1, Ordering::Relaxed);
    }));
    let handle = assets.insert(image()).unwrap();
    assert_eq!(first.load(Ordering::Relaxed), 1);
    assert_eq!(second.load(Ordering::Relaxed), 1);
    drop(a);
    handle.cancel();
    assert_eq!(first.load(Ordering::Relaxed), 1);
    assert_eq!(second.load(Ordering::Relaxed), 2);
    drop(b);
    let _next = assets.insert(image()).unwrap();
    assert_eq!(first.load(Ordering::Relaxed), 1);
    assert_eq!(second.load(Ordering::Relaxed), 2);
}

#[test]
fn a_rejected_video_frame_preserves_the_last_frame_and_cannot_overwrite_a_reused_slot() {
    let assets = ImageAssets::new(ImageAssetBudget {
        images: 1,
        ..Default::default()
    });
    let mut video = assets.video_surface(image()).unwrap();
    let handle = video.image();
    let smaller = DecodedImage::from_rgba(1, 1, vec![0; 4]).unwrap();
    assert!(matches!(
        video.replace(smaller),
        Err(aqua::ReplaceFrameError::Dimensions { .. })
    ));
    assert_eq!(handle.is_opaque(), Some(true));
    handle.cancel();
    let still = assets.insert(image()).unwrap();
    assert!(matches!(
        video.replace(DecodedImage::from_rgba(2, 1, vec![0; 8]).unwrap()),
        Err(aqua::ReplaceFrameError::Unavailable { .. })
    ));
    assert_eq!(still.is_opaque(), Some(true));
}

#[test]
fn video_frames_share_the_animation_reserve_without_lending_it_to_stills() {
    let assets = ImageAssets::new(ImageAssetBudget {
        decoded_bytes: 8,
        animation_reserve: 16,
        ..Default::default()
    });
    let still = assets.insert(image()).unwrap();
    let poster = assets.insert_video_frame(image()).unwrap();
    let next = assets.insert_video_frame(image()).unwrap();
    assert!(matches!(
        assets.insert_video_frame(image()),
        Err(ImageAssetError::OverBudget)
    ));
    drop(poster);
    assert!(matches!(
        assets.insert(image()),
        Err(ImageAssetError::OverBudget)
    ));
    let replacement = assets.insert_video_frame(image()).unwrap();
    drop((next, replacement));
    assert!(matches!(
        assets.insert(image()),
        Err(ImageAssetError::OverBudget)
    ));
    drop(still);
    assert_eq!(assets.stats().decoded_bytes, 0);
}

#[test]
fn still_and_video_uploads_share_decoded_pixel_arc_without_copying() {
    use aqua::{px, ui, Instant as AquaInstant, ManagedUiApp, Style, UiApp};
    use aqua_text::{SharedFonts, SharedRuns};

    let still_bytes: Arc<[u8]> = Arc::from([255, 0, 0, 255, 0, 255, 0, 255]);
    let still_image = DecodedImage::from_shared_rgba(2, 1, Arc::clone(&still_bytes)).unwrap();
    let poster_bytes: Arc<[u8]> = Arc::from([10, 20, 30, 255, 40, 50, 60, 255]);
    let poster_image = DecodedImage::from_shared_rgba(2, 1, Arc::clone(&poster_bytes)).unwrap();
    let next_bytes: Arc<[u8]> = Arc::from([70, 80, 90, 255, 100, 110, 120, 255]);
    let next_image = DecodedImage::from_shared_rgba(2, 1, Arc::clone(&next_bytes)).unwrap();

    let assets = ImageAssets::default();
    let still = assets.insert(still_image).unwrap();
    let mut video = assets.video_surface(poster_image).unwrap();
    let video_handle = video.image();

    let mut ui = UiApp::new(SharedFonts::new(), SharedRuns::new());
    ui.mount(|_| {
        ui::Container::new()
            .child(
                ui::Media::new(still.clone())
                    .style(Style::new().width(px(2.0)).height(px(1.0)))
                    .build(),
            )
            .child(
                ui::Media::new(video_handle.clone())
                    .style(Style::new().width(px(2.0)).height(px(1.0)))
                    .build(),
            )
            .build()
    })
    .unwrap();
    ui.set_viewport(16.0, 16.0, 1.0);
    crate::support::frame(&mut ui, AquaInstant::ZERO);

    let mut app = ManagedUiApp::new(ui, assets);
    let initial = app.synchronize_images(AquaInstant::ZERO).unwrap();
    assert_eq!(initial.len(), 2);
    assert!(initial
        .iter()
        .any(|frame| Arc::ptr_eq(&frame.rgba, &still_bytes)));
    assert!(initial
        .iter()
        .any(|frame| Arc::ptr_eq(&frame.rgba, &poster_bytes)));

    video.replace(next_image).unwrap();
    let updated = app.synchronize_images(AquaInstant::ZERO).unwrap();
    assert_eq!(updated.len(), 1);
    assert!(Arc::ptr_eq(&updated[0].rgba, &next_bytes));
}

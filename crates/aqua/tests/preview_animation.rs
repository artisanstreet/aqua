use std::sync::Arc;
use std::time::{Duration, Instant as WallInstant};

use aqua::render::link::ExternalUpdate;
use aqua::{px, ui, Application, ImageAssets, ImageStatus, Instant, ManagedUiApp, Style, UiApp};
use aqua_core::{DisplayItem, Size};
use aqua_protocol::geometry::{AquaWindowId, LogicalSize};
use aqua_protocol::window::ObservedWindowState;
use aqua_protocol::RenderCommand;
use aqua_text::{SharedFonts, SharedRuns};

mod support;
use aqua_ui::motion::ReducedMotion;
use aqua_ui::tree::{MediaContent, NodeKind};
use support::{Frame, Painter};

fn gif(repeat: image::codecs::gif::Repeat) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        encoder.set_repeat(repeat).unwrap();
        for color in [[255, 0, 0, 255], [0, 255, 0, 255]] {
            encoder
                .encode_frame(image::Frame::from_parts(
                    image::RgbaImage::from_pixel(1, 1, image::Rgba(color)),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(30, 1),
                ))
                .unwrap();
        }
    }
    bytes
}

fn paint(
    app: &mut ManagedUiApp,
    painter: &mut Painter,
    window: &ObservedWindowState,
    ms: u64,
) -> Frame {
    let now = Instant::from_nanos(ms * 1_000_000);
    app.build_scene(window, now);
    let images = app.synchronize_images(now).unwrap();
    for layer in app.take_released_images() {
        painter.release_image(layer);
    }
    for image in images {
        painter.register_image(image.layer, image.width, image.height, &image.rgba);
    }
    painter.paint(app.ui_mut().scene_mut(), Size::new(64.0, 32.0), 1.0)
}

fn color(frame: &Frame, x: usize) -> [u8; 4] {
    frame.pixel(x, 16)
}

#[test]
fn previews_have_per_mount_clocks_and_pause_and_restart_without_losing_frame() {
    let fonts = SharedFonts::new();
    let runs = SharedRuns::new();
    let painters = support::painters(&fonts, &runs);
    #[cfg(windows)]
    assert!(painters.len() > 1, "no D3D12 adapter available");
    for painter in painters {
        eprintln!("backend {}", painter.label);
        previews_run(painter, fonts.clone(), runs.clone());
    }
}

fn previews_run(mut renderer: Painter, fonts: SharedFonts, runs: SharedRuns) {
    let assets = ImageAssets::default();
    let image = assets
        .decode_preview(Arc::<[u8]>::from(gif(image::codecs::gif::Repeat::Infinite)))
        .unwrap();
    let timeout = WallInstant::now() + Duration::from_secs(5);
    while image.status() == ImageStatus::Pending {
        assert!(WallInstant::now() < timeout);
        std::thread::yield_now();
    }
    assert!(matches!(image.status(), ImageStatus::Ready { .. }));
    let mut ui = UiApp::new(fonts, runs);
    ui.mount(|_| {
        ui::Container::new()
            .style(Style::new().row().width(px(64.0)).height(px(32.0)))
            .child(
                ui::Media::new(image.clone())
                    .style(Style::new().width(px(32.0)).height(px(32.0)))
                    .build(),
            )
            .build()
    })
    .unwrap();
    ui.set_viewport(64.0, 32.0, 1.0);
    let mut app = ManagedUiApp::new(ui, assets);
    let mut window = ObservedWindowState::new(
        AquaWindowId::new(1).unwrap(),
        "preview".into(),
        LogicalSize::new(64.0, 32.0),
    );
    window.focused = true;
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    assert_eq!(color(&paint(&mut app, &mut renderer, &window, 0), 16), red);
    assert_eq!(
        color(&paint(&mut app, &mut renderer, &window, 30), 16),
        green
    );
    let root = app.ui().tree().root().unwrap();
    let first = app.ui().tree().get(root).unwrap().children[0];
    let style = app.ui().tree().get(first).unwrap().style.clone();
    let insert = |app: &mut ManagedUiApp| {
        app.ui_mut().tree_mut().insert(
            Some(root),
            NodeKind::Media(MediaContent {
                image: Some(image.clone().into()),
                ..Default::default()
            }),
            style.clone(),
        )
    };
    let second = insert(&mut app);
    let pixels = paint(&mut app, &mut renderer, &window, 35);
    assert_eq!(color(&pixels, 16), green);
    assert_eq!(color(&pixels, 48), red);
    let pixels = paint(&mut app, &mut renderer, &window, 65);
    assert_eq!(color(&pixels, 16), red);
    assert_eq!(color(&pixels, 48), green);
    window.focused = false;
    paint(&mut app, &mut renderer, &window, 70);
    let pixels = paint(&mut app, &mut renderer, &window, 200);
    assert_eq!(color(&pixels, 16), red);
    assert_eq!(color(&pixels, 48), green);
    window.focused = true;
    paint(&mut app, &mut renderer, &window, 220);
    let pixels = paint(&mut app, &mut renderer, &window, 250);
    assert_eq!(color(&pixels, 16), green);
    assert_eq!(color(&pixels, 48), red);
    app.ui_mut()
        .host_mut()
        .motion_mut()
        .set_reduced_motion(ReducedMotion::Reduce, 0.255);
    paint(&mut app, &mut renderer, &window, 255);
    let pixels = paint(&mut app, &mut renderer, &window, 400);
    assert_eq!(color(&pixels, 16), green);
    assert_eq!(color(&pixels, 48), red);
    app.ui_mut()
        .host_mut()
        .motion_mut()
        .set_reduced_motion(ReducedMotion::Full, 0.410);
    paint(&mut app, &mut renderer, &window, 410);
    let pixels = paint(&mut app, &mut renderer, &window, 440);
    assert_eq!(color(&pixels, 16), red);
    assert_eq!(color(&pixels, 48), green);
    app.ui_mut().tree_mut().remove(second);
    paint(&mut app, &mut renderer, &window, 445);
    insert(&mut app);
    let pixels = paint(&mut app, &mut renderer, &window, 450);
    assert_eq!(color(&pixels, 16), red);
    assert_eq!(color(&pixels, 48), red);
}

fn long_gif() -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        encoder
            .set_repeat(image::codecs::gif::Repeat::Infinite)
            .unwrap();
        for index in 0..515 {
            let channel = if index == 514 { 255 } else { index as u8 % 100 };
            encoder
                .encode_frame(image::Frame::from_parts(
                    image::RgbaImage::from_pixel(1, 1, image::Rgba([channel, 0, 0, 255])),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(30, 1),
                ))
                .unwrap();
        }
    }
    bytes
}

#[test]
fn two_players_read_the_same_file_at_independent_offsets_across_a_loop() {
    use aqua_media::decode::animation::{stream::Preview, AnimationFormat};
    use std::io::Write as _;
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&long_gif()).unwrap();
    let Preview::Streaming(stream) =
        Preview::open_file(AnimationFormat::Gif, move || file.reopen()).unwrap()
    else {
        panic!("a 515-frame file must be playable beyond its poster");
    };
    let mut first = stream.playback();
    let mut second = stream.playback();
    let red = |frame: aqua_media::decode::animation::AnimationFrame| {
        frame.image.pixel_at(0, 0).unwrap()[0]
    };
    assert_eq!(red(first.nth(512).unwrap().unwrap()), 1);
    assert_eq!(red(second.next().unwrap().unwrap()), 1);
    assert_eq!(red(first.next().unwrap().unwrap()), 255);
    assert_eq!(red(first.next().unwrap().unwrap()), 0);
    assert_eq!(red(second.next().unwrap().unwrap()), 2);
}

#[test]
fn long_previews_share_a_worker_and_release_their_playheads_when_unmounted() {
    test_long_previews(|assets| {
        assets
            .decode_preview(Arc::<[u8]>::from(long_gif()))
            .unwrap()
    });
}

#[test]
fn file_previews_replay_all_frames_after_leaving_the_viewport() {
    use std::io::Write as _;
    test_long_previews(|assets| {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(&long_gif()).unwrap();
        assets.decode_preview_file_with_guard(file, ()).unwrap()
    });
}

fn test_long_previews(open: impl FnOnce(&ImageAssets) -> aqua::ImageHandle) {
    use aqua::ImageAssetBudget;
    let assets = ImageAssets::new(ImageAssetBudget {
        workers: 1,
        ..ImageAssetBudget::editor()
    });
    let handle = open(&assets);
    let timeout = WallInstant::now() + Duration::from_secs(15);
    while handle.status() == ImageStatus::Pending {
        assert!(WallInstant::now() < timeout);
        std::thread::yield_now();
    }
    assert!(matches!(handle.status(), ImageStatus::Ready { .. }));
    let mut ui = UiApp::new(SharedFonts::new(), SharedRuns::new());
    let view = || {
        let image = || {
            ui::Media::new(handle.clone())
                .style(Style::new().width(px(32.0)).height(px(32.0)))
                .build()
        };
        ui::Container::new()
            .style(Style::new().row().width(px(64.0)).height(px(32.0)))
            .child(image())
            .child(image())
            .build()
    };
    ui.mount(|_| view()).unwrap();
    ui.set_viewport(64.0, 32.0, 1.0);
    let mut app = ManagedUiApp::new(ui, assets);
    let mut window = ObservedWindowState::new(
        AquaWindowId::new(1).unwrap(),
        "preview".into(),
        LogicalSize::new(64.0, 32.0),
    );
    window.focused = true;
    let frames = |app: &mut ManagedUiApp, ms: u64| {
        let now = Instant::from_nanos(ms * 1_000_000);
        app.build_scene(&window, now);
        app.synchronize_images(now).unwrap()
    };
    for index in 0..=515u64 {
        let mut uploads = Vec::new();
        while uploads.len() < 2 {
            assert!(WallInstant::now() < timeout, "waiting for frame {index}");
            uploads.extend(frames(&mut app, index * 30));
            std::thread::yield_now();
        }
        assert_eq!(uploads.len(), 2);
        assert_ne!(uploads[0].layer, uploads[1].layer);
        let expected = if index == 514 {
            255
        } else {
            (index % 515) as u8 % 100
        };
        for upload in uploads {
            assert_eq!(
                upload.rgba.as_ref(),
                &[expected, 0, 0, 255],
                "frame {index}"
            );
        }
    }
    app.ui_mut()
        .refresh(vec![ui::Container::new().build()])
        .unwrap();
    assert!(frames(&mut app, 15500).is_empty());
    assert_eq!(app.take_released_images().len(), 2);
    app.ui_mut().refresh(vec![view()]).unwrap();
    let restarted = frames(&mut app, 15510);
    assert_eq!(restarted.len(), 2);
    assert!(restarted.iter().all(|frame| frame.rgba[0] == 0));
}

fn finite_gif(frames: &[[u8; 4]]) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        encoder
            .set_repeat(image::codecs::gif::Repeat::Finite(1))
            .unwrap();
        for color in frames {
            encoder
                .encode_frame(image::Frame::from_parts(
                    image::RgbaImage::from_pixel(1, 1, image::Rgba(*color)),
                    0,
                    0,
                    image::Delay::from_numer_denom_ms(30, 1),
                ))
                .unwrap();
        }
    }
    bytes
}

fn played_colors(encoded: Vec<u8>, painted_at: &[u64]) -> Vec<[u8; 4]> {
    let fonts = SharedFonts::new();
    let runs = SharedRuns::new();
    let mut renderer = support::painters(&fonts, &runs).remove(0);
    let assets = ImageAssets::default();
    let image = assets.decode_preview(Arc::<[u8]>::from(encoded)).unwrap();
    let timeout = WallInstant::now() + Duration::from_secs(5);
    while image.status() == ImageStatus::Pending {
        assert!(WallInstant::now() < timeout);
        std::thread::yield_now();
    }
    let mut ui = UiApp::new(fonts, runs);
    ui.mount(|_| {
        ui::Container::new()
            .style(Style::new().row().width(px(64.0)).height(px(32.0)))
            .child(
                ui::Media::new(image.clone())
                    .style(Style::new().width(px(32.0)).height(px(32.0)))
                    .build(),
            )
            .build()
    })
    .unwrap();
    ui.set_viewport(64.0, 32.0, 1.0);
    let mut app = ManagedUiApp::new(ui, assets);
    let mut window = ObservedWindowState::new(
        AquaWindowId::new(1).unwrap(),
        "preview".into(),
        LogicalSize::new(64.0, 32.0),
    );
    window.focused = true;
    painted_at
        .iter()
        .map(|ms| {
            let mut frame = paint(&mut app, &mut renderer, &window, *ms);
            while color(&frame, 16)[3] == 0 {
                assert!(
                    WallInstant::now() < timeout,
                    "waiting for the frame at {ms} ms"
                );
                std::thread::yield_now();
                frame = paint(&mut app, &mut renderer, &window, *ms);
            }
            color(&frame, 16)
        })
        .collect()
}

#[test]
fn previews_stop_on_their_last_frame_once_the_declared_plays_are_over() {
    let red = [255, 0, 0, 255];
    let green = [0, 255, 0, 255];
    let colors = played_colors(finite_gif(&[red, green]), &[0, 30, 60, 90, 120, 150, 180]);
    assert_eq!(colors, [red, green, red, green, green, green, green]);
}

#[derive(Debug, PartialEq)]
enum Sent {
    Upload { layer: u64, color: Vec<u8> },
    Release { layer: u64 },
}

#[test]
fn a_host_frame_draws_the_preview_layer_it_uploads_and_releases_it_after_unmounting() {
    let assets = ImageAssets::default();
    let image = assets
        .decode_preview(Arc::<[u8]>::from(gif(image::codecs::gif::Repeat::Infinite)))
        .unwrap();
    let timeout = WallInstant::now() + Duration::from_secs(5);
    while image.status() == ImageStatus::Pending {
        assert!(WallInstant::now() < timeout);
        std::thread::yield_now();
    }
    let mut ui = UiApp::new(SharedFonts::new(), SharedRuns::new());
    ui.mount(|_| {
        ui::Media::new(image.clone())
            .style(Style::new().width(px(32.0)).height(px(32.0)))
            .build()
    })
    .unwrap();
    ui.set_viewport(64.0, 32.0, 1.0);
    let mut app = ManagedUiApp::new(ui, assets);
    let mut window = ObservedWindowState::new(
        AquaWindowId::new(1).unwrap(),
        "preview".into(),
        LogicalSize::new(64.0, 32.0),
    );
    window.focused = true;
    let at = |ms: u64| Instant::from_nanos(ms * 1_000_000);
    let sent = |app: &mut ManagedUiApp, ms: u64| -> Vec<Sent> {
        aqua::run_headless_externals(app, &window, at(ms))
            .into_iter()
            .map(|update| match update {
                ExternalUpdate::Image { layer, rgba, .. } => Sent::Upload {
                    layer,
                    color: rgba.to_vec(),
                },
                ExternalUpdate::Release { layer } => Sent::Release { layer },
                _ => panic!("a preview only uploads and releases pixels"),
            })
            .collect()
    };

    let first = sent(&mut app, 0);
    let [Sent::Upload { layer, color }] = &first[..] else {
        panic!("the first frame uploads the preview once: {first:?}")
    };
    assert_eq!(color, &[255, 0, 0, 255]);
    let layer = *layer;
    let drawn = app
        .take_output(window.id)
        .render
        .into_iter()
        .filter_map(|command| match command {
            RenderCommand::Scene(diff) => Some(diff.upserts),
            _ => None,
        })
        .flatten()
        .filter_map(|(_, item)| match item {
            DisplayItem::Image { layer, .. } => Some(layer),
            _ => None,
        })
        .next_back();
    assert_eq!(drawn, Some(layer));
    assert_eq!(app.build_scene(&window, at(0)), Some(at(30)));

    assert_eq!(
        sent(&mut app, 30),
        [Sent::Upload {
            layer,
            color: vec![0, 255, 0, 255],
        }]
    );
    assert_eq!(app.build_scene(&window, at(30)), Some(at(60)));

    app.ui_mut()
        .refresh(vec![ui::Container::new().build()])
        .unwrap();
    assert_eq!(app.build_scene(&window, at(40)), None);
    assert!(app.synchronize_images(at(40)).unwrap().is_empty());
    assert_eq!(sent(&mut app, 50), [Sent::Release { layer }]);
    assert!(sent(&mut app, 60).is_empty());
}

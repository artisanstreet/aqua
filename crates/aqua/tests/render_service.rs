use std::sync::atomic::Ordering::Relaxed;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant as WallInstant};

use aqua::render::host::{Clock, FrameTarget, RenderStats, Repaint, TargetInit};
use aqua::render::link::{CompositionSink, ExternalUpdate, InitFactory, RenderLink};
use aqua::render::service::RenderService;
use aqua_core::{DisplayItem, Oklch, Rect, Size};
use aqua_protocol::{
    Feedback, FrameId, Instant, RenderDiagnostic, RenderDiagnosticKind, RenderEvent, VectorFeature,
};
use aqua_runtime::RenderSide;
use aqua_scene::Scene;

const INTERVAL: Duration = Duration::from_millis(4);

#[derive(Default)]
struct Probe {
    presents: AtomicU32,
    trims: AtomicU32,
    unshown: AtomicU32,
    frame_waits: AtomicU32,
    invalidations: AtomicU32,
    frames: Mutex<Vec<FrameId>>,
    script: Mutex<Vec<Repaint>>,
    thread: AtomicU64,
    visibility: Mutex<Vec<bool>>,
    startup_left: AtomicU32,
    startup_done: AtomicU32,
    maintenance_at: Mutex<Option<WallInstant>>,
    maintenance_done: AtomicU32,
    maintenance_changes: AtomicBool,
    diagnostics: Mutex<Vec<RenderDiagnostic>>,

    native_pacing: AtomicBool,
}

struct Fake {
    probe: Arc<Probe>,
    _externals: std::sync::mpsc::Receiver<ExternalUpdate>,
}

impl FrameTarget for Fake {
    fn animation_interval(&self, fallback: Duration) -> Duration {
        match self.probe.native_pacing.load(Relaxed) {
            true => Duration::ZERO,
            false => fallback,
        }
    }

    fn wait_frame(&mut self) {
        self.probe.frame_waits.fetch_add(1, Relaxed);
    }

    fn present(&mut self, _side: &mut RenderSide, frame: FrameId) -> Vec<Feedback> {
        self.probe.presents.fetch_add(1, Relaxed);
        self.probe.frames.lock().unwrap().push(frame);
        self.probe.thread.store(
            {
                use std::hash::{Hash, Hasher};
                let mut hasher = std::collections::hash_map::DefaultHasher::new();
                std::thread::current().id().hash(&mut hasher);
                hasher.finish()
            },
            Relaxed,
        );
        match self.probe.unshown.load(Relaxed) {
            0 => vec![Feedback::Presented(frame)],
            left => {
                self.probe.unshown.store(left - 1, Relaxed);
                Vec::new()
            }
        }
    }

    fn diagnostics(&mut self) -> Vec<RenderDiagnostic> {
        std::mem::take(&mut *self.probe.diagnostics.lock().unwrap())
    }

    fn trim(&mut self) -> Vec<Feedback> {
        self.probe.trims.fetch_add(1, Relaxed);
        Vec::new()
    }

    fn startup_pending(&self) -> bool {
        self.probe.startup_left.load(Relaxed) > 0
    }

    fn startup_step(&mut self) {
        self.probe.startup_left.fetch_sub(1, Relaxed);
        self.probe.startup_done.fetch_add(1, Relaxed);
    }

    fn maintenance_in(&mut self) -> Option<Duration> {
        self.probe
            .maintenance_at
            .lock()
            .unwrap()
            .map(|at| at.saturating_duration_since(WallInstant::now()))
    }

    fn maintenance(&mut self) -> bool {
        *self.probe.maintenance_at.lock().unwrap() = None;
        self.probe.maintenance_done.fetch_add(1, Relaxed);
        self.probe.maintenance_changes.load(Relaxed)
    }

    fn invalidate(&mut self) {
        self.probe.invalidations.fetch_add(1, Relaxed);
    }

    fn visibility(&mut self, hidden: bool) {
        self.probe.visibility.lock().unwrap().push(hidden);
    }

    fn repaint(&self) -> Repaint {
        let mut script = self.probe.script.lock().unwrap();
        match script.is_empty() {
            true => Repaint::Settled,
            false => script.remove(0),
        }
    }
}

fn clock() -> Clock {
    let origin = WallInstant::now();
    Arc::new(move || Instant::from_nanos(origin.elapsed().as_nanos() as u64))
}

fn factory(probe: Arc<Probe>) -> InitFactory {
    Box::new(move |context| {
        let externals = context.externals;
        let init: TargetInit = Box::new(move || {
            Ok(Box::new(Fake {
                probe,
                _externals: externals,
            }) as Box<dyn FrameTarget>)
        });
        init
    })
}

fn link(service: &RenderService, probe: &Arc<Probe>) -> RenderLink {
    let composition: CompositionSink = Arc::new(|_| {});
    let wake: aqua_transport::Notify = Arc::new(|| {});
    let mut link = RenderLink::spawn(
        service,
        factory(probe.clone()),
        composition,
        clock(),
        INTERVAL,
        wake,
    );
    link.set_viewport(Size { w: 100.0, h: 100.0 }, 1.0);
    link
}

fn settled_link(service: &RenderService, probe: &Arc<Probe>) -> RenderLink {
    let mut link = link(service, probe);
    wait_until("the viewport frame", || {
        presented_events(&mut link) >= 1 && probe.presents.load(Relaxed) >= 1
    });
    link
}

fn scene_with(color: &str) -> Scene {
    let mut scene = Scene::new();
    scene.insert(DisplayItem::Rect {
        bounds: Rect {
            x: 0.0,
            y: 0.0,
            w: 10.0,
            h: 10.0,
        },
        radius: 0.0,
        fill: Oklch::from_hex(color).unwrap(),
        border_width: 0.0,
        border_color: Oklch::TRANSPARENT,
        shadow: None,
    });
    scene
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = WallInstant::now() + Duration::from_secs(5);
    while !done() {
        assert!(
            WallInstant::now() < deadline,
            "timed out waiting for {what}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn presented_events(link: &mut RenderLink) -> usize {
    link.poll()
        .iter()
        .filter(|event| matches!(event, RenderEvent::Presented(_)))
        .count()
}

fn stats_of(link: &RenderLink) -> &Arc<RenderStats> {
    link.stats()
}

#[test]
fn scheduled_maintenance_repaints_once_without_trimming() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let mut link = settled_link(&service, &probe);
    let base = probe.presents.load(Relaxed);
    let invalidations = probe.invalidations.load(Relaxed);
    probe.maintenance_changes.store(true, Relaxed);
    *probe.maintenance_at.lock().unwrap() = Some(WallInstant::now() + Duration::from_millis(20));
    link.push_scene(&mut scene_with("#336699"));
    wait_until("the maintenance repaint", || {
        probe.presents.load(Relaxed) >= base + 2 && probe.maintenance_done.load(Relaxed) == 1
    });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(probe.presents.load(Relaxed), base + 2);
    assert_eq!(probe.maintenance_done.load(Relaxed), 1);
    assert_eq!(stats_of(&link).trims.load(Relaxed), 0);
    assert!(probe.invalidations.load(Relaxed) > invalidations);
}

#[test]
fn a_slow_drawing_found_by_the_renderer_reaches_the_application_once() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let mut link = settled_link(&service, &probe);
    let mut scene = scene_with("#336699");
    let node = scene.ordered().next().unwrap().0;
    let slow = RenderDiagnostic {
        node,
        kind: RenderDiagnosticKind::VectorRasterized {
            feature: VectorFeature::Filter,
        },
    };
    *probe.diagnostics.lock().unwrap() = vec![slow];
    let mut received = Vec::new();
    link.push_scene(&mut scene);
    wait_until("the frame that found it", || {
        let events = link.poll();
        let presented = events
            .iter()
            .any(|event| matches!(event, RenderEvent::Presented(_)));
        received.extend(events.into_iter().filter_map(|event| match event {
            RenderEvent::Diagnostic(diagnostic) => Some(diagnostic),
            _ => None,
        }));
        presented
    });
    received.extend(link.poll().into_iter().filter_map(|event| match event {
        RenderEvent::Diagnostic(diagnostic) => Some(diagnostic),
        _ => None,
    }));
    assert_eq!(received, vec![slow]);
}

#[test]
fn unchanged_maintenance_returns_to_sleep_without_repainting() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let mut link = settled_link(&service, &probe);
    let base = probe.presents.load(Relaxed);
    *probe.maintenance_at.lock().unwrap() = Some(WallInstant::now() + Duration::from_millis(20));
    link.push_scene(&mut scene_with("#336699"));
    wait_until("the maintenance check", || {
        probe.maintenance_done.load(Relaxed) == 1
    });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(probe.presents.load(Relaxed), base + 1);
    assert_eq!(probe.maintenance_done.load(Relaxed), 1);
    assert_eq!(stats_of(&link).trims.load(Relaxed), 0);
}

#[test]
fn batched_scenes_advance_the_same_presentation_fence_as_direct_updates() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let mut link = settled_link(&service, &probe);
    let first = link.submitted();
    link.push_scene(&mut scene_with("#336699"));
    let diff = aqua_runtime::emit_scene_diff(&mut scene_with("#993366"));
    link.push_commands([
        aqua_protocol::RenderCommand::Viewport {
            size: Size::new(102.0, 100.0),
            scale: 1.0,
        },
        aqua_protocol::RenderCommand::Scene(diff),
    ]);
    let expected = first + 2;
    assert_eq!(link.submitted(), expected);
    let deadline = WallInstant::now() + Duration::from_secs(5);
    while link.stats().scenes_presented.load(Relaxed) < expected {
        let remaining = deadline.saturating_duration_since(WallInstant::now());
        assert!(!remaining.is_zero() && link.wait_event(remaining).is_some());
    }
}

#[test]
fn completion_and_unchanged_commands_do_not_consume_another_frame_slot() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let mut link = settled_link(&service, &probe);
    assert_eq!(probe.frame_waits.load(Relaxed), 1);
    let stepped = stats_of(&link).stepped_ns.load(Relaxed);
    link.push_commands([aqua_protocol::RenderCommand::Viewport {
        size: Size::new(100.0, 100.0),
        scale: 1.0,
    }]);
    wait_until("the unchanged viewport to be processed", || {
        stats_of(&link).stepped_ns.load(Relaxed) > stepped
    });
    assert_eq!(probe.frame_waits.load(Relaxed), 1);
    assert_eq!(probe.presents.load(Relaxed), 1);
    assert_eq!(presented_events(&mut link), 0);
    link.set_viewport(Size::new(101.0, 100.0), 1.0);
    wait_until("the changed viewport completion", || {
        presented_events(&mut link) == 1
    });
    assert_eq!(probe.frame_waits.load(Relaxed), 2);
    assert_eq!(probe.presents.load(Relaxed), 2);
}

#[test]
fn a_quiet_turn_does_not_delay_new_content_on_a_hardware_paced_target() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let mut link = RenderLink::spawn(
        &service,
        factory(probe.clone()),
        Arc::new(|_| {}),
        clock(),
        Duration::from_secs(30),
        Arc::new(|| {}),
    );
    let size = Size::new(100.0, 100.0);
    link.set_viewport(size, 1.0);
    wait_until("first presentation", || presented_events(&mut link) == 1);
    let stepped = stats_of(&link).stepped_ns.load(Relaxed);
    link.push_commands([aqua_protocol::RenderCommand::Viewport { size, scale: 1.0 }]);
    wait_until("the unchanged viewport", || {
        stats_of(&link).stepped_ns.load(Relaxed) > stepped
    });
    assert_eq!(probe.frame_waits.load(Relaxed), 1);
    link.push_scene(&mut scene_with("#00ff00"));
    wait_until("new content before the fallback interval", || {
        presented_events(&mut link) == 1
    });
    assert_eq!(probe.frame_waits.load(Relaxed), 2);
}

#[test]
fn a_scene_that_never_reaches_the_screen_is_still_answered() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let mut link = settled_link(&service, &probe);
    probe.unshown.store(1, Relaxed);
    link.push_scene(&mut scene_with("#ff0000"));
    let mut events = Vec::new();
    wait_until("the unshown scene to be answered", || {
        events.extend(link.poll());
        !events.is_empty()
    });
    assert!(events.contains(&RenderEvent::Skipped));
    assert!(!events
        .iter()
        .any(|event| matches!(event, RenderEvent::Presented(_))));
    link.push_scene(&mut scene_with("#00ff00"));
    let mut events = Vec::new();
    wait_until("the shown scene to present", || {
        events.extend(link.poll());
        events
            .iter()
            .any(|event| matches!(event, RenderEvent::Presented(_)))
    });
    assert!(!events.contains(&RenderEvent::Skipped));
}

#[test]
fn windows_share_one_thread_and_idle_windows_do_nothing() {
    let service = RenderService::new().unwrap();
    let (a, b) = (Arc::new(Probe::default()), Arc::new(Probe::default()));
    let mut first = link(&service, &a);
    let mut second = link(&service, &b);
    let mut scene_a = scene_with("#ff0000");
    let mut scene_b = scene_with("#00ff00");
    let bases = (a.presents.load(Relaxed), b.presents.load(Relaxed));
    first.push_scene(&mut scene_a);
    second.push_scene(&mut scene_b);
    wait_until("both windows to present", || {
        a.presents.load(Relaxed) > bases.0 && b.presents.load(Relaxed) > bases.1
    });
    assert_eq!(a.thread.load(Relaxed), b.thread.load(Relaxed));
    std::thread::sleep(Duration::from_millis(80));
    let settled = (a.presents.load(Relaxed), b.presents.load(Relaxed));
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        (a.presents.load(Relaxed), b.presents.load(Relaxed)),
        settled,
        "idle windows kept presenting"
    );
    let _ = (presented_events(&mut first), presented_events(&mut second));
}

#[test]
fn pending_content_is_repainted_until_it_settles() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let mut link = settled_link(&service, &probe);
    let base = probe.presents.load(Relaxed);
    *probe.script.lock().unwrap() = vec![
        Repaint::Poll(Duration::from_millis(3)),
        Repaint::Poll(Duration::from_millis(3)),
        Repaint::Poll(Duration::from_millis(3)),
    ];
    link.push_scene(&mut scene_with("#336699"));
    wait_until("four presents", || probe.presents.load(Relaxed) >= base + 4);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(probe.presents.load(Relaxed), base + 4);
    assert_eq!(stats_of(&link).forced.load(Relaxed), 3);
    assert_eq!(
        probe.invalidations.load(Relaxed),
        3,
        "items that were pending need a full repaint"
    );
    let frames = probe.frames.lock().unwrap().clone();
    assert!(frames[base as usize..]
        .windows(2)
        .all(|pair| pair[0] == pair[1]));
}

#[test]
fn continuous_animation_keeps_presenting_until_it_stops() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let mut link = settled_link(&service, &probe);
    let base = probe.presents.load(Relaxed);
    *probe.script.lock().unwrap() = vec![Repaint::NextFrame; 12];
    link.push_scene(&mut scene_with("#336699"));
    wait_until("thirteen presents", || {
        probe.presents.load(Relaxed) >= base + 13
    });
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(probe.presents.load(Relaxed), base + 13);
    assert_eq!(presented_events(&mut link), 13);
}

#[test]
#[cfg_attr(
    target_os = "macos",
    ignore = "4 ms timed waits take about 16 ms on the macos-15 runner, so 4 ms animation repaints arrive at 60 Hz (14.MA)"
)]
fn an_animating_scene_uses_the_display_interval_without_waking_the_app_or_the_damage_baseline() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let mut link = settled_link(&service, &probe);
    link.push_scene(&mut scene_with("#336699"));
    wait_until("the scene frame", || probe.presents.load(Relaxed) >= 2);
    std::thread::sleep(Duration::from_millis(50));
    presented_events(&mut link);
    let base = probe.presents.load(Relaxed);
    let invalidations = probe.invalidations.load(Relaxed);
    *probe.script.lock().unwrap() = vec![Repaint::Animating; 100];
    link.set_viewport(Size { w: 100.0, h: 101.0 }, 1.0);
    std::thread::sleep(Duration::from_millis(300));
    let presents = probe.presents.load(Relaxed) - base;
    assert!(
        (35..=95).contains(&presents),
        "{presents} animation presents in 300 ms"
    );
    assert_eq!(
        probe.invalidations.load(Relaxed),
        invalidations,
        "animation repaints must keep the damage baseline"
    );
    assert!(
        presented_events(&mut link) <= 1,
        "animation repaints must not report to the app"
    );
}

#[test]
fn hidden_window_pauses_animation_repaints_until_shown() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let mut link = settled_link(&service, &probe);
    *probe.script.lock().unwrap() = vec![Repaint::Animating; 200];
    link.push_scene(&mut scene_with("#336699"));
    wait_until("animation to start", || probe.presents.load(Relaxed) >= 4);
    link.set_hidden(true);
    std::thread::sleep(Duration::from_millis(60));
    let paused = probe.presents.load(Relaxed);
    std::thread::sleep(Duration::from_millis(120));
    assert_eq!(
        probe.presents.load(Relaxed),
        paused,
        "hidden window kept presenting animation frames"
    );
    link.set_hidden(false);
    wait_until("animation to resume when shown", || {
        probe.presents.load(Relaxed) > paused
    });
}

#[test]
fn an_arriving_image_forces_one_full_repaint() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let mut link = settled_link(&service, &probe);
    let first = probe.presents.load(Relaxed);
    link.push_scene(&mut scene_with("#336699"));
    wait_until("the first present", || probe.presents.load(Relaxed) > first);
    std::thread::sleep(Duration::from_millis(50));
    let before = probe.presents.load(Relaxed);
    link.external(ExternalUpdate::whole_image(
        1,
        1,
        1,
        Arc::from(vec![255u8; 4]),
    ));
    wait_until("the repaint", || probe.presents.load(Relaxed) > before);
    std::thread::sleep(Duration::from_millis(80));
    assert_eq!(probe.presents.load(Relaxed), before + 1);
    assert_eq!(probe.invalidations.load(Relaxed), 1);
    assert_eq!(
        presented_events(&mut link),
        2,
        "forced frames report their presentation"
    );
}

#[test]
fn a_trim_request_runs_once_without_presenting() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let mut link = settled_link(&service, &probe);
    let first = probe.presents.load(Relaxed);
    link.push_scene(&mut scene_with("#336699"));
    wait_until("the first present", || probe.presents.load(Relaxed) > first);
    std::thread::sleep(Duration::from_millis(50));
    let before = probe.presents.load(Relaxed);
    link.request_trim();
    wait_until("the trim", || probe.trims.load(Relaxed) > 0);
    assert!(!stats_of(&link).trim.load(Relaxed));
    presented_events(&mut link);
    link.push_scene(&mut scene_with("#996633"));
    wait_until("the next scene", || presented_events(&mut link) == 1);
    assert_eq!(probe.trims.load(Relaxed), 1);
    assert_eq!(probe.presents.load(Relaxed), before + 1);
}

#[test]
fn closing_one_window_leaves_the_others_running() {
    let service = RenderService::new().unwrap();
    let (a, b) = (Arc::new(Probe::default()), Arc::new(Probe::default()));
    let first = settled_link(&service, &a);
    let mut second = settled_link(&service, &b);
    drop(first);
    let settled = b.presents.load(Relaxed);
    second.push_scene(&mut scene_with("#336699"));
    wait_until("the survivor to present", || {
        b.presents.load(Relaxed) > settled
    });
    let after_close = b.presents.load(Relaxed);
    second.push_scene(&mut scene_with("#996633"));
    wait_until("another frame", || b.presents.load(Relaxed) > after_close);
    let closed_at = a.presents.load(Relaxed);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(a.presents.load(Relaxed), closed_at);
}

#[test]
fn hiding_and_showing_a_window_reaches_its_target_once_per_change() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let link = link(&service, &probe);
    link.set_hidden(true);
    wait_until("the hide", || *probe.visibility.lock().unwrap() == [true]);
    link.set_hidden(true);
    link.set_hidden(false);
    wait_until("the show", || {
        *probe.visibility.lock().unwrap() == [true, false]
    });
    std::thread::sleep(Duration::from_millis(60));
    assert_eq!(*probe.visibility.lock().unwrap(), vec![true, false]);
}

#[test]
fn startup_steps_run_one_per_idle_turn_without_presenting() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    probe.startup_left.store(6, Relaxed);
    let mut link = settled_link(&service, &probe);
    wait_until("every startup step", || {
        link.poll();
        probe.startup_done.load(Relaxed) == 6
    });
    let presents = probe.presents.load(Relaxed);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(probe.startup_done.load(Relaxed), 6);
    assert_eq!(probe.presents.load(Relaxed), presents);
}

#[test]
fn a_scene_arriving_during_the_frame_slot_wait_is_presented_immediately() {
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc::{channel, Receiver, Sender};

    struct ControlledTarget {
        pause: Arc<AtomicBool>,
        waiting: Sender<()>,
        resume: Receiver<()>,
        shown: Sender<Option<Oklch>>,
    }

    impl FrameTarget for ControlledTarget {
        fn wait_frame(&mut self) {
            if self.pause.swap(false, Relaxed) {
                self.waiting.send(()).unwrap();
                self.resume.recv_timeout(Duration::from_secs(5)).unwrap();
            }
        }

        fn present(&mut self, side: &mut RenderSide, frame: FrameId) -> Vec<Feedback> {
            let fill = side.scene().ordered().find_map(|(_, item)| match item {
                DisplayItem::Rect { fill, .. } => Some(*fill),
                _ => None,
            });
            self.shown.send(fill).unwrap();
            vec![Feedback::Presented(frame)]
        }
    }

    let service = RenderService::new().unwrap();
    let pause = Arc::new(AtomicBool::new(false));
    let target_pause = pause.clone();
    let (waiting, waited) = channel();
    let (resume, resumed) = channel();
    let (shown, displayed) = channel();
    let factory: InitFactory = Box::new(move |_| {
        Box::new(move || {
            Ok(Box::new(ControlledTarget {
                pause: target_pause,
                waiting,
                resume: resumed,
                shown,
            }) as Box<dyn FrameTarget>)
        })
    });
    let mut link = RenderLink::spawn(
        &service,
        factory,
        Arc::new(|_| {}),
        clock(),
        INTERVAL,
        Arc::new(|| {}),
    );
    link.set_viewport(Size::new(100.0, 100.0), 1.0);
    displayed.recv_timeout(Duration::from_secs(5)).unwrap();
    pause.store(true, Relaxed);
    link.push_scene(&mut scene_with("#ff0000"));
    waited.recv_timeout(Duration::from_secs(5)).unwrap();
    link.push_scene(&mut scene_with("#00ff00"));
    resume.send(()).unwrap();
    assert_eq!(
        displayed.recv_timeout(Duration::from_secs(5)).unwrap(),
        Some(Oklch::from_hex("#00ff00").unwrap())
    );
    wait_until("both scenes to be acknowledged", || {
        link.stats().scenes_presented.load(Relaxed) == 2
    });
    assert_eq!(link.stats().scenes_applied.load(Relaxed), 2);
    link.shutdown();
}

#[test]
fn hardware_paced_animation_does_not_sleep_between_available_slots() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let mut link = settled_link(&service, &probe);
    let base = probe.presents.load(Relaxed);
    probe.native_pacing.store(true, Relaxed);
    *probe.script.lock().unwrap() = vec![Repaint::Animating; 40];
    let started = WallInstant::now();
    link.set_viewport(Size { w: 100.0, h: 101.0 }, 1.0);
    wait_until("the hardware-paced frames", || {
        probe.presents.load(Relaxed) >= base + 41
    });
    assert!(started.elapsed() < INTERVAL * 30);
}

#[test]
fn expensive_background_repaints_remain_bounded_with_immediate_presentation() {
    let service = RenderService::new().unwrap();
    let probe = Arc::new(Probe::default());
    let mut link = settled_link(&service, &probe);
    let base = probe.presents.load(Relaxed);
    probe.native_pacing.store(true, Relaxed);
    *probe.script.lock().unwrap() = vec![Repaint::Heavy; 8];
    let started = WallInstant::now();
    link.set_viewport(Size { w: 100.0, h: 101.0 }, 1.0);
    wait_until("the bounded background frames", || {
        probe.presents.load(Relaxed) >= base + 9
    });
    assert!(started.elapsed() >= Duration::from_millis(230));
}

#[cfg(target_os = "macos")]
mod autorelease {
    use super::*;
    use objc2::rc::{Retained, Weak};
    use objc2::runtime::NSObject;
    use std::cell::RefCell;

    thread_local! {
        static LAST: RefCell<Option<Weak<NSObject>>> = const { RefCell::new(None) };
    }

    struct Autoreleasing {
        survivors: Arc<AtomicU32>,
        checked: Arc<AtomicU32>,
        _externals: std::sync::mpsc::Receiver<ExternalUpdate>,
    }

    impl FrameTarget for Autoreleasing {
        fn wait_frame(&mut self) {}

        fn present(&mut self, _side: &mut RenderSide, frame: FrameId) -> Vec<Feedback> {
            let object = NSObject::new();
            let previous = LAST.replace(Some(Weak::from_retained(&object)));
            let _ = Retained::autorelease_return(object);
            if let Some(previous) = previous {
                if previous.load().is_some() {
                    self.survivors.fetch_add(1, Relaxed);
                }
                self.checked.fetch_add(1, Relaxed);
            }
            vec![Feedback::Presented(frame)]
        }
    }

    #[test]
    fn objects_autoreleased_while_presenting_are_freed_before_the_next_frame() {
        let service = RenderService::new().unwrap();
        let survivors = Arc::new(AtomicU32::new(0));
        let checked = Arc::new(AtomicU32::new(0));
        let target = (survivors.clone(), checked.clone());
        let factory: InitFactory = Box::new(move |context| {
            let externals = context.externals;
            let init: TargetInit = Box::new(move || {
                Ok(Box::new(Autoreleasing {
                    survivors: target.0,
                    checked: target.1,
                    _externals: externals,
                }) as Box<dyn FrameTarget>)
            });
            init
        });
        let composition: CompositionSink = Arc::new(|_| {});
        let wake: aqua_transport::Notify = Arc::new(|| {});
        let mut link = RenderLink::spawn(&service, factory, composition, clock(), INTERVAL, wake);
        link.set_viewport(Size { w: 100.0, h: 100.0 }, 1.0);
        wait_until("the first frame", || presented_events(&mut link) >= 1);
        ["#336699", "#996633", "#669933"]
            .into_iter()
            .for_each(|color| {
                link.push_scene(&mut scene_with(color));
                wait_until("the next frame", || presented_events(&mut link) >= 1);
            });
        assert!(checked.load(Relaxed) >= 3);
        assert_eq!(
            survivors.load(Relaxed),
            0,
            "Metal drawables and command buffers autoreleased on the render thread would pile up for the whole session"
        );
    }
}

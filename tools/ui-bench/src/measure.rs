use crate::{Args, Framework};
use anyhow::{bail, ensure, Context, Result};
use fakeland::scenario::prelude::{secs, Button, Position, Scenario};
use fakeland::{
    reactor_fn, App, CaptureOptions, CaptureSpec, CaptureTarget, Decorations, Event, Fakeland,
    FrameCapture, LaunchSpec, OutputConfig, RecordSpec, RendererChoice, Roi, SamplingConfig,
    Session, Trace, VideoFormat, WindowRef,
};
use fakeland_types::{Hz, Nanos, Rect};
use serde::Serialize;
use std::fs;
use std::path::Path;
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant};
use ui_bench::metrics::{frames, usage, Frames, StreamEnd, Usage};
use ui_bench::pixels;
use ui_bench::schedule::Slot;

#[derive(Serialize)]
pub struct Trial {
    pub framework: Framework,
    pub launch: usize,
    pub round: u32,
    pub startup_ms: f64,
    pub idle: Usage,
    pub clicks: Frames,
    pub active: Usage,
    pub stream: Frames,
    pub wakes: u64,
    pub late_wakes: u64,
    pub max_late_ms: f64,
}

fn prepare_desktop(session: &Session) -> Result<()> {
    let response = Command::new("gdbus")
        .args([
            "call",
            "--address",
            session.dbus_address().context("missing private bus")?,
            "--timeout",
            "10",
            "--dest",
            "org.freedesktop.portal.Desktop",
            "--object-path",
            "/org/freedesktop/portal/desktop",
            "--method",
            "org.freedesktop.portal.Settings.ReadAll",
            "['org.freedesktop.appearance']",
        ])
        .output()
        .context("start the desktop settings portal with gdbus")?;
    ensure!(
        response.status.success(),
        "desktop settings portal unavailable: {}",
        String::from_utf8_lossy(&response.stderr)
    );
    Ok(())
}

fn screenshot(session: &Session) -> Result<fakeland::Image> {
    Ok(session
        .blocking_screenshot(CaptureTarget::default(), CaptureOptions::default())?
        .image)
}

fn launch(session: &Session, spec: LaunchSpec, out: &Path) -> Result<(App, f64)> {
    let ready = session.blocking_install_reactor(reactor_fn(|record, cx| {
        if let Event::Presented { .. } = record.event
            && let Ok(shot) = cx.capture(&CaptureTarget::default())
            && pixels::verify(&shot.image, 0).is_ok()
        {
            cx.emit((record.t, shot.image));
        }
    }))?;
    let start = session.clock().now();
    let app = session.blocking_launch(spec)?;
    loop {
        if let Some((time, image)) = ready.try_recv() {
            ready.blocking_remove()?;
            fs::write(out.join("initial.png"), image.encode_png()?)?;
            return Ok((app, time.since(start).as_millis_f64()));
        }
        if let Some(exit) = app.try_wait() {
            bail!("program exited during launch {exit:?}\n{}", app.stderr());
        }
        if session.clock().now().since(start) > Nanos::from_secs(20) {
            let image = screenshot(session)?;
            fs::write(out.join("failed.png"), image.encode_png()?)?;
            bail!(
                "no verified content after 20 seconds, {:?}\n{}",
                pixels::verify(&image, 0),
                app.stderr()
            );
        }
        sleep(Duration::from_millis(5));
    }
}

fn process_count(session: &Session) -> Result<u32> {
    let snapshot = session.blocking_resources()?;
    ensure!(snapshot.processes.len() == 1, "expected one program tree");
    Ok(snapshot.processes[0].processes)
}

fn idle(session: &Session, duration: Duration) -> Result<Usage> {
    let capture = session.blocking_begin_capture()?;
    let start = session.clock().now();
    sleep(duration);
    let end = session.clock().now();
    let trace = session.blocking_end_capture(capture)?;
    usage(&trace, process_count(session)?, start, end)
}

enum Phase {
    Isolated,
    Stream,
}

fn sequence(count: u32, rate: f64) -> Result<Scenario> {
    let mut plan = Scenario::builder("advance");
    for index in 0..count {
        let at = f64::from(index) / rate;
        plan = plan
            .at(secs(at))
            .button(Button::Left, true)
            .at(secs(at + 0.001))
            .button(Button::Left, false);
    }
    Ok(plan.build()?)
}

fn deliver(session: &Session, scenario: Scenario) -> Result<()> {
    let run = session.blocking_run(scenario)?.blocking_wait()?;
    ensure!(run.ok, "click sequence failed: {:?}", run.error);
    Ok(())
}

fn isolated(session: &Session, count: u32, strip: CaptureTarget) -> Result<()> {
    let click = sequence(1, 1.0)?;
    let mut expected = 1;
    let displayed = session.blocking_install_reactor(reactor_fn(move |record, cx| {
        if matches!(record.event, Event::Presented { .. })
            && let Ok(shot) = cx.capture(&strip)
            && pixels::identify(&shot.image, expected, expected).is_ok()
        {
            cx.emit(expected);
            expected += 1;
        }
    }))?;
    for sample in 1..=count {
        deliver(session, click.clone())?;
        let deadline = Instant::now() + Duration::from_secs(5);
        sleep(Duration::from_secs_f64(1.0 / 7.0));
        while displayed.try_recv() != Some(sample) {
            ensure!(
                Instant::now() < deadline,
                "no response to isolated click {sample}"
            );
            sleep(Duration::from_millis(5));
        }
    }
    displayed.blocking_remove()?;
    Ok(())
}

fn drive(
    session: &Session,
    args: &Args,
    phase: Phase,
    out: &Path,
) -> Result<(Trace, FrameCapture)> {
    let (seconds, last) = match phase {
        Phase::Isolated => (args.clicks.div_ceil(7), args.clicks),
        Phase::Stream => (args.seconds, args.clicks + args.hz * args.seconds),
    };
    let trace = session.blocking_begin_capture()?;
    let drain = Duration::from_secs(u64::from((3 * seconds).max(10)));
    let region = Rect::new(
        scene::GRID_X as i32,
        scene::cell_rect(0, 0).center().1 as i32,
        (scene::COLUMNS * scene::STEP_X) as i32,
        1,
    );
    let capture = session.blocking_begin_frame_capture(
        CaptureSpec::every_presented(WindowRef::Focused)
            .with_roi(region)
            .with_max_frames((u64::from(seconds) + drain.as_secs() + 1) as usize * 240),
    )?;
    let strip = CaptureTarget::Roi {
        roi: Roi::Window {
            window: WindowRef::Focused,
            rect: Some(region),
        },
    };
    match phase {
        Phase::Isolated => isolated(session, args.clicks, strip)?,
        Phase::Stream => {
            let count = args.seconds * args.hz;
            let mut end = StreamEnd::InputEdges(count * 2);
            let ready = session.blocking_install_reactor(reactor_fn(move |record, cx| {
                let next = end.observe(&record.event, || {
                    cx.capture(&strip)
                        .is_ok_and(|shot| pixels::identify(&shot.image, last, last).is_ok())
                });
                if next == StreamEnd::Complete && next != end {
                    cx.emit(());
                }
                end = next;
            }))?;
            deliver(session, sequence(count, args.hz.into())?)?;
            let deadline = Instant::now() + drain;
            while ready.try_recv().is_none() {
                if Instant::now() >= deadline {
                    fs::write(out.join("failed.png"), screenshot(session)?.encode_png()?)?;
                    bail!("timed out waiting for presentation of sample {last}");
                }
                sleep(Duration::from_millis(5));
            }
            ready.blocking_remove()?;
        }
    }
    let captured = session.blocking_end_frame_capture(capture)?;
    let trace = session.blocking_end_capture(trace)?;
    let shot = screenshot(session)?;
    if let Err(error) = pixels::verify(&shot, last) {
        fs::write(out.join("failed.png"), shot.encode_png()?)?;
        return Err(error.context("final sample missing"));
    }
    Ok((trace, captured))
}

pub fn run(
    framework: Framework,
    slot: Slot,
    args: &Args,
    profile: &Path,
    out: &Path,
) -> Result<Trial> {
    let round = slot.round;
    fs::create_dir_all(out)?;
    let portals = profile.join("config/xdg-desktop-portal");
    fs::create_dir_all(&portals)?;
    fs::write(portals.join("portals.conf"), "[preferred]\ndefault=gtk\n")?;
    let builder = Fakeland::builder()
        .output(OutputConfig::new("DP-1").mode(
            scene::WIDTH as i32,
            scene::HEIGHT as i32,
            Hz(args.hz.into()),
        ))
        .renderer(RendererChoice::Pixman)
        .decorations(Decorations::ServerSide)
        .sampling(
            SamplingConfig::every(Nanos::from_millis(100))
                .gpu(false)
                .gpu_process(false)
                .energy(false),
        )
        .lateness_threshold(Nanos::from_millis(2))
        .timer_spin(Nanos::from_micros(250))
        .env("XDG_CURRENT_DESKTOP", "fakeland")
        .env(
            "XDG_CONFIG_HOME",
            profile.join("config").display().to_string(),
        )
        .env("XDG_DATA_HOME", profile.join("data").display().to_string())
        .env(
            "XDG_CACHE_HOME",
            profile.join("cache").display().to_string(),
        );
    let session = if args.software {
        builder
            .env("LIBGL_ALWAYS_SOFTWARE", "1")
            .env("VK_LOADER_DRIVERS_SELECT", "*lvp*")
    } else {
        builder
    }
    .start()?;
    prepare_desktop(&session)?;
    fs::write(out.join("before.png"), screenshot(&session)?.encode_png()?)?;
    let recording = if args.record && round == 0 {
        let recording = session.blocking_record(
            RecordSpec::output(out.join("warmup.mp4"))
                .format(VideoFormat::Mp4)
                .fps(Hz(30.0)),
        )?;
        sleep(Duration::from_millis(350));
        Some(recording)
    } else {
        None
    };
    fakeland::block_on(session.reset_validity())?;
    let (app, startup_ms) = launch(&session, framework.launch()?, out)?;
    let measured = (|| -> Result<Trial> {
        sleep(Duration::from_millis(800));
        let idle = idle(&session, Duration::from_millis(args.idle_ms))?;
        let (x, y) = scene::BUTTON.center();
        session.blocking_pointer_move(Position::output(x.into(), y.into()))?;
        sleep(Duration::from_millis(100));
        let (trace, capture) = drive(&session, args, Phase::Isolated, out)?;
        let clicks = frames(&trace, capture, 0, args.clicks, 0.0)?;
        ensure!(
            clicks.is_isolated(),
            "isolated clicks were merged or overlapped"
        );
        sleep(Duration::from_millis(200));
        let count = args.seconds * args.hz;
        let (trace, capture) = drive(&session, args, Phase::Stream, out)?;
        let stream = frames(
            &trace,
            capture,
            args.clicks,
            count,
            f64::from(args.seconds) * 1000.0,
        )?;
        let active = usage(
            &trace,
            process_count(&session)?,
            stream.first_input,
            stream.last_display,
        )?;
        let validity = session.blocking_validity()?;
        if let Some(recording) = recording {
            let video = recording.blocking_stop()?;
            fs::write(out.join("recording.json"), serde_json::to_vec(&video)?)?;
            ensure!(video.ok(), "warmup recording failed: {:?}", video.error);
            ensure!(
                video.rendered > u64::from(args.clicks) && video.dropped == 0,
                "incomplete recording: {}",
                video.to_text()
            );
        }
        let image = screenshot(&session)?;
        fs::write(out.join("final.png"), image.encode_png()?)?;
        Ok(Trial {
            framework,
            launch: slot.launch,
            round,
            startup_ms,
            idle,
            clicks,
            active,
            stream,
            wakes: validity.wakes,
            late_wakes: validity.late_wakes,
            max_late_ms: validity.max_lateness.as_millis_f64(),
        })
    })();
    let stderr = app.stderr();
    fs::write(out.join("stderr.log"), &stderr)?;
    session.blocking_shutdown()?;
    measured.with_context(|| format!("{} trial {round}\n{stderr}", framework.name()))
}

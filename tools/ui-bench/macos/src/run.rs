use crate::driver::{elapsed, hz, now, ns, App, Family, Processes};
use anyhow::{ensure, Context, Result};
use clap::{Parser, ValueEnum};
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::sleep;
use std::time::{Duration, Instant};
use ui_bench_macos::{identify, stream, Frame, RECORD};

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq)]
enum Pass {
    Stock,
    Display,
    Resources,
    Record,
}

#[derive(Parser)]
struct Options {
    #[arg(
        long,
        value_delimiter = ',',
        default_value = "aqua,rune,gpui,electron,tauri"
    )]
    programs: Vec<String>,
    #[arg(long, value_delimiter = ',', default_value = "stock,display,resources")]
    passes: Vec<Pass>,
    #[arg(long, value_delimiter = ',', default_value = "60,144", value_parser = clap::value_parser!(u32).range(1..=240))]
    rates: Vec<u32>,
    #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u32).range(1..=100))]
    trials: u32,
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..=60))]
    seconds: u32,
    #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u32).range(1..=100))]
    clicks: u32,
    #[arg(long, default_value_t = 1500, value_parser = clap::value_parser!(u64).range(500..=60000))]
    idle_ms: u64,
    #[arg(long, default_value = "results/mac")]
    out: PathBuf,
}

fn binary(name: &str, pass: Pass) -> PathBuf {
    match (name, pass) {
        ("electron", Pass::Stock) => "target/electron/Electron.app/Contents/MacOS/Electron".into(),
        ("electron", _) => "target/mac/capture/Electron.app/Contents/MacOS/Electron".into(),
        (_, Pass::Stock) => format!("target/mac/stock/{name}-bench").into(),
        _ => format!("target/mac/capture/{name}-bench").into(),
    }
}

fn size(path: &Path) -> Result<u64> {
    let meta = path.symlink_metadata()?;
    if meta.is_dir() {
        fs::read_dir(path)?.try_fold(0, |sum, entry| Ok(sum + size(&entry?.path())?))
    } else {
        Ok(meta.len())
    }
}

fn until(t: Instant) {
    sleep(t.saturating_duration_since(Instant::now()));
}

fn send(app: &mut App, action: u8) -> Result<u64> {
    let pipe = app.0.stdin.as_mut().context("missing input pipe")?;
    let start = now();
    pipe.write_all(&[action])?;
    Ok(start)
}

fn click(app: &mut App) -> Result<u64> {
    send(app, b'd')?;
    sleep(Duration::from_micros(500));
    send(app, b'u')
}

fn await_grid(app: &mut App, path: &Path, sample: u32) -> Result<Frame> {
    let start = Instant::now();
    loop {
        ensure!(
            app.0.try_wait()?.is_none(),
            "client exited at sample {sample}"
        );
        if let Ok(file) = File::open(path) {
            let complete = file.metadata()?.len() / RECORD as u64;
            if complete > 0 {
                let mut bytes = [0; RECORD];
                file.read_exact_at(&mut bytes, (complete - 1) * RECORD as u64)?;
                if let Some(frame) = identify(&bytes, sample, sample)?.first() {
                    return Ok(*frame);
                }
            }
        }
        if start.elapsed().as_secs() >= 8 {
            let bytes = fs::read(path)?;
            let start = (bytes.len() / RECORD).saturating_sub(1) * RECORD;
            let last = identify(&bytes[start..], 0, sample + 10)?;
            anyhow::bail!(
                "expected grid {sample}, observed {last:?} in {} records",
                bytes.len() / RECORD
            );
        }
        sleep(Duration::from_millis(10));
    }
}

fn timed_input(
    app: &mut App,
    count: u32,
    rate: u32,
    family: Option<&Family>,
) -> Result<(Vec<u64>, Option<crate::driver::Usage>)> {
    let mut releases = Vec::new();
    let mut counters = Vec::new();
    let start = Instant::now();
    let mut next = start;
    for index in 0..count {
        until(start + Duration::from_secs_f64(index as f64 / rate as f64));
        if let Some(family) = family
            && Instant::now() >= next
        {
            counters.push(family.sample()?);
            next += Duration::from_millis(100);
        }
        releases.push(click(app)?);
    }
    until(start + Duration::from_secs_f64(count as f64 / rate as f64));
    let usage = family
        .map(|family| {
            counters.push(family.sample()?);
            family.usage(&counters)
        })
        .transpose()?;
    Ok((releases, usage))
}

fn observed(
    app: &mut App,
    path: &Path,
    rate: u32,
    opts: &Options,
    epoch: u64,
    record: bool,
) -> Result<Value> {
    await_grid(app, path, 0)?;
    send(app, b'm')?;
    sleep(Duration::from_millis(250));
    let mut clicks = Vec::new();
    let isolated = if record { 0 } else { opts.clicks };
    for n in 1..=isolated {
        let released = click(app)?;
        sleep(Duration::from_millis(143));
        await_grid(app, path, n)?;
        clicks.push(released);
    }
    let count = rate * opts.seconds;
    let (releases, _) = timed_input(app, count, rate, None)?;
    sleep(Duration::from_millis(250));
    send(app, b's')?;
    await_grid(app, path, isolated + count)?;
    let bytes = fs::read(path)?;
    let mut frames = identify(&bytes, 0, isolated + count)?;
    ensure!(
        frames.first().map(|f| f.sample) == Some(0),
        "no initial grid"
    );
    ensure!(frames.len() > isolated as usize, "missing isolated updates");
    let sustained = frames.split_off(isolated as usize + 1);
    let response_ms = clicks
        .iter()
        .zip(&frames[1..])
        .enumerate()
        .map(|(i, (&start, frame))| {
            ensure!(
                frame.sample == i as u32 + 1 && frame.displayed >= start,
                "invalid isolated update"
            );
            Ok(elapsed(start, frame.displayed))
        })
        .collect::<Result<Vec<_>>>()?;
    let sustained = stream(releases, sustained, isolated, rate, ns())?;
    Ok(json!({
        "initial_grid_ms": elapsed(epoch, frames[0].displayed),
        "complete_records": bytes.len() / RECORD,
        "isolated": { "releases": clicks, "frames": frames[1..], "response_ms": response_ms },
        "stream": sustained,
    }))
}

struct Trial<'a> {
    name: &'a str,
    pass: Pass,
    rate: u32,
    round: u32,
    opts: &'a Options,
}

impl Trial<'_> {
    fn directory(&self) -> PathBuf {
        self.opts.out.join(format!(
            "{:03}-{}-{:?}-{}",
            self.round, self.name, self.pass, self.rate
        ))
    }

    fn run(&self) -> Result<Value> {
        let Self {
            name,
            pass,
            rate,
            round,
            opts,
        } = *self;
        let directory = self.directory();
        fs::create_dir(&directory)?;
        let capture = directory.as_path();
        let frames = capture.join("frames.bin");
        let mut launch = Command::new(binary(name, pass).canonicalize()?);
        launch
            .stdout(Stdio::null())
            .stderr(File::create(directory.join("stderr.log"))?);
        if pass != Pass::Stock {
            launch
                .stdin(Stdio::piped())
                .env(
                    "UI_BENCH_LAYOUT",
                    Path::new("target/layout.json").canonicalize()?,
                )
                .env("UI_BENCH_CAPTURE", capture.canonicalize()?)
                .env(
                    "UI_BENCH_RECORD",
                    if pass == Pass::Record { "1" } else { "0" },
                )
                .env(
                    "UI_BENCH_DEFER",
                    if pass == Pass::Resources { "1" } else { "0" },
                );
        }
        let before = Processes::read()?;
        let refresh = hz();
        let start = now();
        let mut app = App(launch.spawn()?);
        let mapped = app.mapped()?;
        let result = match pass {
            Pass::Stock | Pass::Resources => {
                sleep(Duration::from_millis(800));
                let family = before.family(app.0.id(), name == "tauri")?;
                let gpu = family.gpu_clients()?;
                let value = if pass == Pass::Stock {
                    let mut counters = vec![family.sample()?];
                    let deadline = Instant::now() + Duration::from_millis(opts.idle_ms);
                    while Instant::now() < deadline {
                        sleep(Duration::from_millis(100));
                        counters.push(family.sample()?);
                    }
                    json!({ "idle": family.usage(&counters)?, "gpu_clients": gpu })
                } else {
                    send(&mut app, b'm')?;
                    sleep(Duration::from_millis(150));
                    let count = rate * opts.seconds;
                    let (releases, active) = timed_input(&mut app, count, rate, Some(&family))?;
                    sleep(Duration::from_millis(250));
                    send(&mut app, b's')?;
                    send(&mut app, b'v')?;
                    let verified = await_grid(&mut app, &frames, count)?;
                    json!({ "active": active, "releases": releases, "final_sample": verified.sample, "gpu_clients": gpu })
                };
                ensure!(
                    family == before.family(app.0.id(), name == "tauri")?,
                    "process set changed during measurement"
                );
                value
            }
            Pass::Display | Pass::Record => {
                observed(&mut app, &frames, rate, opts, start, pass == Pass::Record)?
            }
        };
        let delivery = if pass == Pass::Stock {
            Value::Null
        } else {
            let path = directory.join("events.json");
            let start = Instant::now();
            while !path.exists() {
                ensure!(start.elapsed().as_secs() < 2, "event counts unavailable");
                sleep(Duration::from_millis(10));
            }
            let events: Value = serde_json::from_slice(&fs::read(path)?)?;
            let count = rate * opts.seconds
                + if pass == Pass::Display {
                    opts.clicks
                } else {
                    0
                };
            ensure!(
                events["presses"] == count
                    && events["releases"] == count
                    && events["reordered"] == 0,
                "AppKit delivery mismatch for {count} clicks: {events}"
            );
            events
        };
        ensure!(app.0.try_wait()?.is_none(), "premature exit");
        ensure!(hz() == refresh, "display rate changed");
        drop(app);
        if pass == Pass::Resources || pass == Pass::Display {
            fs::remove_file(frames)?;
        }
        let row = json!({
            "program": name, "round": round, "pass": format!("{pass:?}"), "rate": rate,
            "refresh_hz": refresh, "tick_ns": ns(), "epoch": start,
            "mapped_ms": elapsed(start, mapped), "result": result, "delivery": delivery,
        });
        fs::write(directory.join("trial.json"), serde_json::to_vec(&row)?)?;
        Ok(row)
    }
}

pub fn suite() -> Result<()> {
    let opts = Options::parse();
    fs::create_dir_all(&opts.out)?;
    let mut sizes = serde_json::Map::new();
    for name in &opts.programs {
        ensure!(
            !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "invalid program name"
        );
        let path = if name == "electron" {
            PathBuf::from("target/electron")
        } else {
            binary(name, Pass::Stock)
        };
        ensure!(
            sizes.insert(name.clone(), json!(size(&path)?)).is_none(),
            "duplicate program"
        );
    }
    fs::write(
        opts.out.join("bytes.json"),
        serde_json::to_vec_pretty(&sizes)?,
    )?;
    let mut conditions = Vec::new();
    for pass in opts.passes.iter().copied() {
        match pass {
            Pass::Stock => conditions.push((pass, 0)),
            _ => conditions.extend(opts.rates.iter().map(|&r| (pass, r))),
        }
    }
    let mut report = File::create_new(opts.out.join("trials.jsonl"))?;
    let mut failures = File::create_new(opts.out.join("failures.jsonl"))?;
    let mut failed = 0;
    for round in 0..=opts.trials {
        let shift = round.saturating_sub(1) as usize;
        for position in 0..opts.programs.len() {
            let index = (shift + position) % opts.programs.len();
            let name = &opts.programs[index];
            for step in 0..conditions.len() {
                let (pass, rate) = conditions[(step + index + shift) % conditions.len()];
                if round > 0 && pass == Pass::Record {
                    continue;
                }
                let trial = Trial {
                    name,
                    pass,
                    rate,
                    round,
                    opts: &opts,
                };
                let label = format!("round {round} {name} {pass:?} {rate}");
                let row = match trial.run() {
                    Ok(row) => row,
                    Err(error) => {
                        let delivery = fs::read(trial.directory().join("events.json"))
                            .ok()
                            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
                        let failure = json!({
                            "round": round, "program":name, "pass":format!("{pass:?}"), "rate":rate, "error":format!("{error:#}"),
                            "delivery":delivery,
                        });
                        writeln!(failures, "{failure}")?;
                        eprintln!("{label} failed: {error:#}");
                        failed += 1;
                        sleep(Duration::from_millis(300));
                        continue;
                    }
                };
                let result = &row["result"];
                let metric = match pass {
                    Pass::Stock => &row["mapped_ms"],
                    Pass::Resources => &result["active"]["cpu_percent"],
                    _ => &result["stream"]["updates_per_second"],
                };
                eprintln!("{label} {metric}");
                if round > 0 {
                    writeln!(report, "{row}")?;
                }
                sleep(Duration::from_millis(300));
            }
        }
    }
    ensure!(failed == 0, "{failed} failed launches, see failures.jsonl");
    Ok(())
}

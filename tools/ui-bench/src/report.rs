use crate::{measure::Trial, Args, Framework, Run};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use serde_json::json;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use ui_bench::metrics::{delivery, percentile};

const CAPTURE: &str = match option_env!("UI_BENCH_PRESENTATION_CAPTURE") {
    Some(_) => "synchronous",
    None => "deferred",
};

fn bytes(path: &Path) -> Result<u64> {
    let info = path.symlink_metadata()?;
    if !info.is_dir() {
        return Ok(info.len());
    }
    fs::read_dir(path)?.try_fold(0, |size, item| Ok(size + bytes(&item?.path())?))
}

fn compressed(path: &Path) -> Result<u64> {
    let mut archive = Command::new("tar")
        .args([
            "--sort=name",
            "--mtime=@0",
            "--owner=0",
            "--group=0",
            "-cf",
            "-",
        ])
        .current_dir(path.parent().context("missing payload directory")?)
        .arg(path.file_name().context("missing payload name")?)
        .stdout(Stdio::piped())
        .spawn()?;
    let mut gzip = Command::new("gzip")
        .arg("-n6")
        .stdin(archive.stdout.take().context("missing archive")?)
        .stdout(Stdio::piped())
        .spawn()?;
    let size = std::io::copy(
        &mut gzip.stdout.take().context("missing gzip stream")?,
        &mut std::io::sink(),
    )?;
    ensure!(
        gzip.wait()?.success() && archive.wait()?.success(),
        "compression failed"
    );
    Ok(size)
}

fn output(command: &mut Command) -> String {
    command
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        .unwrap_or_else(|| "unknown".into())
}

#[derive(Serialize)]
struct Size {
    framework: Framework,
    bytes: u64,
    tar_gzip_bytes: u64,
}

fn launches(count: u32) -> String {
    match count {
        1 => "one measured launch".to_owned(),
        n => format!("{n} measured launches"),
    }
}

fn distribution(run: &Run, framework: Framework, metric: fn(&Trial) -> f64) -> String {
    let values = run
        .trials
        .iter()
        .filter(|t| t.framework == framework)
        .map(metric);
    format!(
        "{:.1} ({:.1}–{:.1})",
        percentile(values.clone(), 0.5),
        percentile(values.clone(), 0.25),
        percentile(values, 0.75),
    )
}

pub fn save(args: &Args, runs: &[Run]) -> Result<()> {
    let mut sizes = Vec::new();
    for &framework in &args.frameworks {
        sizes.push(Size {
            framework,
            bytes: bytes(framework.payload())?,
            tar_gzip_bytes: compressed(framework.payload())?,
        });
    }
    for run in runs {
        save_run(&run.config, &run.trials, &sizes)?;
    }
    let [warm, high, fresh] = runs else {
        return Ok(());
    };
    let mut report = format!(
        "# Desktop UI comparison\n\nEach program gets {} per condition. The three conditions run consecutively for each program. The order of programs and conditions rotates. Values show the median and the middle 50% of trials. Startup uses a 60 Hz display. Updates/s counts distinct displayed samples and includes time to finish queued work.\n\n",
        launches(args.trials)
    );
    writeln!(report, "The compositor uses {CAPTURE} pixel readback.\n")?;
    writeln!(report, "| Program | New profile ms | Warm profile ms | 60 Hz updates/s | 120 Hz updates/s | Shipped MiB |")?;
    writeln!(report, "|---|---:|---:|---:|---:|---:|")?;
    for size in &sizes {
        let framework = size.framework;
        writeln!(
            report,
            "| {} | {} | {} | {} | {} | {:.2} |",
            framework.name(),
            distribution(fresh, framework, |t| t.startup_ms),
            distribution(warm, framework, |t| t.startup_ms),
            distribution(warm, framework, |t| t.stream.fps()),
            distribution(high, framework, |t| t.stream.fps()),
            size.bytes as f64 / 1048576.0,
        )?;
    }
    writeln!(report, "\nShipped size includes Electron’s runtime and excludes system libraries such as WebKitGTK. Each detailed report includes input latency, frame pacing, CPU, proportional memory and compressed sizes.\n")?;
    for run in runs {
        let folder = run.config.out.strip_prefix(&args.out)?.display();
        let profile = if run.config.fresh_profile {
            "new"
        } else {
            "warm"
        };
        writeln!(report, "- [{} Hz, {profile} profile]({folder}/report.md) · [Raw JSON]({folder}/measurements.json)", run.config.hz)?;
    }
    fs::write(args.out.join("report.md"), &report)?;
    print!("{report}");
    Ok(())
}

fn save_run(args: &Args, trials: &[Trial], sizes: &[Size]) -> Result<()> {
    let launches = launches(args.trials);
    let mut report = format!(
        "# Desktop UI benchmark\n\nEach framework gets one warmup and {launches}. Each run renders a {} × {} service monitor on a {} Hz virtual display. A click advances {} rows of {} cells and updates their request rates, latencies and the sample counter.\n\n",
        scene::WIDTH, scene::HEIGHT, args.hz, scene::SERVICES.len(), scene::COLUMNS
    );
    if args.suite {
        writeln!(report, "Each program runs all three conditions in succession. Every round rotates the program order and the order of conditions. The JSON launch numbers give the overall sequence across all three reports.\n")?;
    }
    writeln!(report, "| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |")?;
    writeln!(report, "|---|---:|---:|---:|---:|---:|---:|---:|---:|")?;
    let mut timing = String::from("| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |\n|---|---:|---:|---:|---:|---:|---:|---:|---:|\n");
    let period = 1000.0 / f64::from(args.hz);
    let mut deadlines = format!(
        "| Framework | CPU ms/update | Shown / requested | By {period:.2} ms | By {:.2} ms |\n|---|---:|---:|---:|---:|\n",
        2.0 * period
    );
    let mut deliveries = BTreeMap::new();
    for size in sizes {
        let framework = size.framework;
        let rows = trials
            .iter()
            .filter(|row| row.framework == framework)
            .collect::<Vec<_>>();
        let median = |metric: fn(&Trial) -> f64| percentile(rows.iter().copied().map(metric), 0.5);
        writeln!(
            report,
            "| {} | {:.1} | {:.1} | {:.1} | {:.2} | {:.1} | {:.1} | {:.2} | {:.2} |",
            framework.name(),
            median(|t| t.startup_ms),
            median(|t| t.idle.pss_mib),
            median(|t| t.active.pss_mib),
            median(|t| t.idle.cpu_percent),
            median(|t| t.active.cpu_percent),
            median(|t| t.stream.fps()),
            size.bytes as f64 / 1048576.0,
            size.tar_gzip_bytes as f64 / 1048576.0,
        )?;
        let commit = rows
            .iter()
            .flat_map(|r| &r.clicks.input_to_commit_us)
            .map(|&n| n as f64 / 1000.0);
        let display = rows
            .iter()
            .flat_map(|r| &r.clicks.input_to_present_us)
            .map(|&n| n as f64 / 1000.0);
        writeln!(
            timing,
            "| {} | {:.1} | {:.2} | {:.2} | {:.2} | {:.2} | {:.1} | {:.1} | {:.2} |",
            framework.name(),
            percentile(rows.iter().map(|r| r.startup_ms), 0.95),
            percentile(commit, 0.5),
            percentile(display.clone(), 0.5),
            percentile(display, 0.95),
            percentile(rows.iter().flat_map(|r| r.stream.intervals()), 0.95),
            median(|t| t.stream.final_update_ms()),
            median(
                |t| 100.0 * (1.0 - t.stream.samples.len() as f64 / f64::from(t.stream.requested))
            ),
            100.0 * rows.iter().map(|r| r.late_wakes).sum::<u64>() as f64
                / rows.iter().map(|r| r.wakes).sum::<u64>() as f64,
        )?;
        let summary = delivery(
            args.hz,
            rows.iter().map(|row| (&row.stream, row.active.cpu_percent)),
        )?;
        writeln!(
            deadlines,
            "| {} | {:.2} | {} / {} | {:.1}% | {:.1}% |",
            framework.name(),
            summary.median_cpu_ms_per_update,
            summary.displayed,
            summary.requested,
            100.0 * summary.within_one_period as f64 / summary.requested as f64,
            100.0 * summary.within_two_periods as f64 / summary.requested as f64,
        )?;
        deliveries.insert(framework.name(), summary);
    }
    writeln!(report, "\n{timing}\n{deadlines}")?;
    writeln!(report, "The deadlines cover one and two refresh periods from button release. Percentages include all requested updates across trials, including skips. CPU ms/update is the median trial estimate from active CPU use and visible updates per second.\n")?;
    let cpu = fs::read_to_string("/proc/cpuinfo")?
        .lines()
        .find_map(|line| {
            line.strip_prefix("model name")
                .and_then(|rest| rest.split_once(':'))
                .map(|(_, value)| value.trim().to_owned())
        })
        .unwrap_or_default();
    let kernel = output(Command::new("uname").arg("-srmo"));
    let rust = output(Command::new("rustc").arg("--version"));
    let revision = output(Command::new("git").args(["rev-parse", "HEAD"]));
    let mut vulkan = Command::new("vulkaninfo");
    if args.software {
        vulkan.env("VK_LOADER_DRIVERS_SELECT", "*lvp*");
    }
    let devices: Vec<_> = output(vulkan.arg("--summary"))
        .lines()
        .filter(|line| line.contains("deviceName") || line.contains("driverInfo"))
        .map(|line| line.trim().to_owned())
        .collect();
    writeln!(report, "Measured on {cpu} with {kernel} and {rust}. The compositor uses {CAPTURE} pixel readback.\n")?;
    if args.software {
        writeln!(report, "The compositor uses Pixman. Clients request software rendering for OpenGL and Vulkan.\n")?;
    }
    let profile = if args.fresh_profile {
        "Every launch gets new XDG config, data and cache directories. The system file cache stays warm."
    } else {
        "Each framework reuses its own XDG config, data and cache directories after warmup."
    };
    writeln!(report, "After the desktop settings portal responds, startup runs from process launch to the first presentation with verified content. {profile} Each round starts new processes and rotates which framework starts first.\n")?;
    writeln!(report, "Each trial idles for {} ms and measures {} individual clicks. Each response must appear before the next click. The sustained test then sends {} clicks per second for {} seconds. Latency begins at button release. Updates/s counts distinct displayed samples and includes time to drain queued work. Final update measures the delay from the last release to its displayed result. Skipped updates never appeared as distinct frames. Late wakes measure how often the compositor missed a deadline by over 2 ms.\n", args.idle_ms, args.clicks, args.hz, args.seconds)?;
    writeln!(report, "The tables show trial medians, pooled click and frame percentiles, and the fraction of all late wakes. Every 100 ms the runner samples the program and its descendants. Proportional set size (PSS) divides each shared page among processes using it. CPU uses 100% per logical core. Sizes cover files shipped with the program, including Electron’s runtime and excluding system libraries such as WebKitGTK. The JSON includes per-frame timings, summed RSS, peak memory, swap and process counts.")?;
    let data = json!({ "args": args, "capture": CAPTURE, "cpu": cpu, "kernel": kernel, "rust": rust, "revision": revision, "vulkan": devices, "sizes": sizes, "delivery": deliveries, "trials": trials });
    fs::write(
        args.out.join("measurements.json"),
        serde_json::to_vec(&data)?,
    )?;
    fs::write(args.out.join("report.md"), &report)?;
    print!("{report}");
    Ok(())
}

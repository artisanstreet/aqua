use crate::{measure::Trial, Args};
use anyhow::{ensure, Context, Result};
use serde_json::json;
use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};
use ui_bench::metrics::percentile;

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

pub fn save(args: &Args, trials: &[Trial]) -> Result<()> {
    let launches = match args.trials {
        1 => "one measured launch".to_owned(),
        n => format!("{n} measured launches"),
    };
    let mut report = format!(
        "# Desktop UI benchmark\n\nEach framework gets one warmup and {launches}. Each run renders a {} × {} service monitor on a {} Hz virtual display. A click advances {} rows of {} cells and updates their request rates, latencies and the sample counter.\n\n",
        scene::WIDTH, scene::HEIGHT, args.hz, scene::SERVICES.len(), scene::COLUMNS
    );
    let mut sizes = Vec::new();
    writeln!(report, "| Framework | Startup ms | Idle PSS MiB | Active PSS MiB | Idle CPU % | Active CPU % | Updates/s | Shipped MiB | .tar.gz MiB |")?;
    writeln!(report, "|---|---:|---:|---:|---:|---:|---:|---:|---:|")?;
    let mut timing = String::from("| Framework | P95 startup ms | Click to commit ms | Click to display ms | P95 click ms | P95 frame gap ms | Final update ms | Skipped % | Late wakes % |\n|---|---:|---:|---:|---:|---:|---:|---:|---:|\n");
    for &framework in &args.frameworks {
        let rows = trials
            .iter()
            .filter(|row| row.framework == framework)
            .collect::<Vec<_>>();
        let median = |metric: fn(&Trial) -> f64| percentile(rows.iter().copied().map(metric), 0.5);
        let size = bytes(framework.payload())?;
        let gzip = compressed(framework.payload())?;
        sizes.push(json!({ "framework": framework, "bytes": size, "tar_gzip_bytes": gzip }));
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
            size as f64 / 1048576.0,
            gzip as f64 / 1048576.0,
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
    }
    writeln!(report, "\n{timing}")?;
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
    writeln!(report, "Measured on {cpu} with {kernel} and {rust}.\n")?;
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
    let data = json!({ "args": args, "cpu": cpu, "kernel": kernel, "rust": rust, "revision": revision, "vulkan": devices, "sizes": sizes, "trials": trials });
    fs::write(
        args.out.join("measurements.json"),
        serde_json::to_vec(&data)?,
    )?;
    fs::write(args.out.join("report.md"), &report)?;
    print!("{report}");
    Ok(())
}

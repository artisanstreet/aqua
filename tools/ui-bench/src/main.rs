mod measure;
mod report;

use anyhow::{ensure, Context, Result};
use clap::{Parser, ValueEnum};
use fakeland::LaunchSpec;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
enum Framework {
    Aqua,
    Rune,
    #[serde(rename = "GPUI")]
    Gpui,
    Electron,
    Tauri,
}

impl Framework {
    fn name(self) -> &'static str {
        match self {
            Self::Aqua => "Aqua",
            Self::Rune => "Rune",
            Self::Gpui => "GPUI",
            Self::Electron => "Electron",
            Self::Tauri => "Tauri",
        }
    }

    fn payload(self) -> &'static Path {
        Path::new(match self {
            Self::Aqua => "target/release/aqua-bench",
            Self::Rune => "rune/target/release/rune-bench",
            Self::Gpui => "target/release/gpui-bench",
            Self::Electron => "target/electron",
            Self::Tauri => "target/release/tauri-bench",
        })
    }

    fn launch(self) -> Result<LaunchSpec> {
        let path = self.payload().canonicalize()?;
        Ok(match self {
            Self::Electron => LaunchSpec::new(path.join("electron").display().to_string())
                .arg("--ozone-platform=wayland"),
            _ => LaunchSpec::new(path.display().to_string()),
        })
    }
}

#[derive(Parser, Serialize)]
#[command(about = "Measure service monitor performance on an isolated Wayland display")]
struct Args {
    #[arg(
        long,
        value_delimiter = ',',
        help = "Programs to launch in the first round, in order",
        default_value = "aqua,rune,gpui,electron,tauri"
    )]
    frameworks: Vec<Framework>,
    #[arg(long, help = "Measured launches per program, after one warmup", default_value_t = 5, value_parser = clap::value_parser!(u32).range(1..=100))]
    trials: u32,
    #[arg(long, help = "Display refresh rate and sustained clicks per second", default_value_t = 120, value_parser = clap::value_parser!(u32).range(30..=240))]
    hz: u32,
    #[arg(long, help = "Duration of sustained input", default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..=60))]
    seconds: u32,
    #[arg(long, help = "Separate button clicks to measure latency", default_value_t = 16, value_parser = clap::value_parser!(u32).range(3..=100))]
    clicks: u32,
    #[arg(long, help = "Idle sampling duration in milliseconds", default_value_t = 2000, value_parser = clap::value_parser!(u64).range(500..=60000))]
    idle_ms: u64,
    #[arg(long, help = "Select Mesa software rendering for GL and Vulkan")]
    software: bool,
    #[arg(
        long,
        help = "Start each launch with new XDG config, data and cache directories"
    )]
    fresh_profile: bool,
    #[arg(
        long,
        help = "Record the unscored warmup of each program to MP4 with FFmpeg"
    )]
    record: bool,
    #[arg(
        long,
        default_value = "results",
        help = "Directory for measurements, screenshots and the report"
    )]
    out: PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();
    let mut order = args.frameworks.clone();
    ensure!(!order.is_empty(), "choose at least one framework");
    for (index, framework) in order.iter().enumerate() {
        ensure!(!order[..index].contains(framework), "duplicate framework");
        ensure!(
            framework.payload().exists(),
            "build {} first with just build",
            framework.name()
        );
    }
    let mut profiles = tempfile::tempdir()?;
    let mut trials = Vec::new();
    fs::create_dir_all(&args.out)?;
    for round in 0..=args.trials {
        if args.fresh_profile && round > 0 {
            profiles = tempfile::tempdir()?;
        }
        for &framework in &order {
            let name = framework.name();
            let out = args.out.join(name.to_lowercase()).join(round.to_string());
            let profile = profiles.path().join(name);
            fs::create_dir_all(&profile)?;
            eprintln!("{name}  {round}/{}", args.trials);
            let trial = measure::run(framework, round, &args, &profile, &out)
                .with_context(|| format!("{name} trial {round}"))?;
            eprintln!(
                "  {:.1} ms startup, {:.1} MiB idle, {:.1} fps, {}/{} late wakes",
                trial.startup_ms,
                trial.idle.pss_mib,
                trial.stream.fps(),
                trial.late_wakes,
                trial.wakes
            );
            fs::write(out.join("trial.json"), serde_json::to_vec(&trial)?)?;
            if round > 0 {
                trials.push(trial);
            }
        }
        if round > 0 {
            order.rotate_left(1);
        }
    }
    report::save(&args, &trials)
}

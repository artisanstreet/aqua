use anyhow::{ensure, Context, Result};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::{Duration, Instant};

unsafe extern "C" {
    fn ticks_now() -> u64;
    fn tick_ns() -> f64;
    fn display_hz() -> f64;
    fn find_window(pid: i32, width: i32, height: i32) -> bool;
    fn process_usage(pid: i32, cpu: *mut u64, memory: *mut u64) -> bool;
}

pub fn now() -> u64 {
    unsafe { ticks_now() }
}

pub fn ns() -> f64 {
    unsafe { tick_ns() }
}

pub fn hz() -> f64 {
    unsafe { display_hz() }
}

pub fn elapsed(from: u64, to: u64) -> f64 {
    (to - from) as f64 * ns() / 1e6
}

pub struct App(pub Child);

impl App {
    pub fn mapped(&mut self) -> Result<u64> {
        let start = Instant::now();
        while !unsafe {
            find_window(
                self.0.id() as i32,
                scene::WIDTH as i32,
                scene::HEIGHT as i32,
            )
        } {
            ensure!(self.0.try_wait()?.is_none(), "client exited before opening");
            ensure!(start.elapsed().as_secs() < 10, "no matching window");
            sleep(Duration::from_millis(1));
        }
        Ok(now())
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[derive(Clone)]
pub struct Processes(BTreeMap<i32, (i32, String)>);

const WEBKIT: [&str; 3] = [
    "com.apple.WebKit.GPU",
    "com.apple.WebKit.Networking",
    "com.apple.WebKit.WebContent",
];

impl Processes {
    pub fn read() -> Result<Self> {
        let output = Command::new("/bin/ps")
            .args(["-axo", "pid=,ppid=,comm="])
            .output()?;
        ensure!(output.status.success(), "could not enumerate helpers");
        let rows = String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| {
                let mut fields = line.split_whitespace();
                let pid = fields.next()?.parse().ok()?;
                let parent = fields.next()?.parse().ok()?;
                let path = fields.collect::<Vec<_>>().join(" ");
                let name = path.rsplit('/').next()?;
                Some((pid, (parent, name.to_owned())))
            })
            .collect();
        Ok(Self(rows))
    }

    pub fn family(&self, pid: u32, webkit: bool) -> Result<Family> {
        let current = Self::read()?.0;
        let mut ids = BTreeSet::from([pid as i32]);
        if webkit {
            for name in WEBKIT {
                let added = current
                    .iter()
                    .filter(|(id, (_, exe))| exe == name && !self.0.contains_key(id))
                    .map(|(&id, _)| id)
                    .collect::<Vec<_>>();
                ensure!(
                    added.len() == 1,
                    "ambiguous new {name} processes: {}",
                    added.len()
                );
                ids.insert(added[0]);
            }
        }
        loop {
            let count = ids.len();
            for (&id, (parent, _)) in &current {
                if ids.contains(parent) {
                    ids.insert(id);
                }
            }
            if ids.len() == count {
                break;
            }
        }
        let members = ids
            .into_iter()
            .map(|id| {
                let (_, name) = current.get(&id).context("missing process")?;
                Ok((id, name.clone()))
            })
            .collect::<Result<_>>()?;
        Ok(Family(members))
    }
}

#[derive(PartialEq)]
pub struct Family(BTreeMap<i32, String>);

pub struct Counter {
    at: u64,
    cpu: u64,
    memory: u64,
}

#[derive(Serialize)]
pub struct Usage {
    pub processes: Vec<String>,
    pub duration_ms: f64,
    pub cpu_ms: f64,
    pub cpu_percent: f64,
    pub footprint_mib: Vec<f64>,
}

impl Family {
    pub fn gpu_clients(&self) -> Result<Vec<String>> {
        let out = Command::new("/usr/sbin/ioreg")
            .args(["-r", "-c", "AGXAccelerator", "-l", "-w0", "-d2"])
            .output()?;
        ensure!(out.status.success(), "could not inspect Apple GPU clients");
        let registry = String::from_utf8_lossy(&out.stdout);
        Ok(self
            .0
            .iter()
            .filter(|(pid, _)| registry.contains(&format!("\"pid {pid},")))
            .map(|(_, name)| name.clone())
            .collect())
    }

    pub fn sample(&self) -> Result<Counter> {
        let mut cpu = 0;
        let mut memory = 0;
        for (&id, name) in &self.0 {
            let (mut time, mut bytes) = (0, 0);
            ensure!(
                unsafe { process_usage(id, &mut time, &mut bytes) },
                "missing usage for {name}"
            );
            cpu += time;
            memory += bytes;
        }
        Ok(Counter {
            at: now(),
            cpu,
            memory,
        })
    }

    pub fn usage(&self, counters: &[Counter]) -> Result<Usage> {
        ensure!(counters.len() >= 2, "missing process counters");
        let start = &counters[0];
        let stop = counters.last().unwrap();
        let duration_ms = elapsed(start.at, stop.at);
        let cpu_ms = elapsed(start.cpu, stop.cpu);
        Ok(Usage {
            processes: self.0.values().cloned().collect(),
            duration_ms,
            cpu_ms,
            cpu_percent: 100.0 * cpu_ms / duration_ms,
            footprint_mib: counters
                .iter()
                .map(|c| c.memory as f64 / 1048576.0)
                .collect(),
        })
    }
}

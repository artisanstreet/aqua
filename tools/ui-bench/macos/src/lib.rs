use anyhow::{bail, ensure, Context, Result};
use scene::{level, COLUMNS, SCALE, SERVICES};
use serde::Serialize;

pub const CELLS: usize = SERVICES.len() * COLUMNS as usize;
pub const RECORD: usize = 24 + 4 * CELLS;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Frame {
    pub sample: u32,
    pub displayed: u64,
    pub received: u64,
}

fn matches(pixels: &[u8], sample: u32) -> bool {
    pixels
        .as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .all(|(i, pixel)| {
            let index = i as u32;
            let expected = SCALE[level(index / COLUMNS, index % COLUMNS, sample)].to_le_bytes();
            pixel[3] == 255 && (0..3).all(|c| pixel[c].abs_diff(expected[c]) <= 5)
        })
}

pub fn identify(bytes: &[u8], first: u32, last: u32) -> Result<Vec<Frame>> {
    let mut frames = Vec::<Frame>::new();
    for record in bytes.as_chunks::<RECORD>().0 {
        let displayed = u64::from_le_bytes(record[..8].try_into()?);
        let received = u64::from_le_bytes(record[8..16].try_into()?);
        let missing = u64::from_le_bytes(record[16..24].try_into()?);
        if missing != 0 {
            if frames.is_empty() {
                continue;
            }
            bail!("missing text at {displayed}, label mask {missing:#x}");
        }
        let pixels = &record[24..];
        let start = frames.last().map_or(first, |f| f.sample);
        let Some(sample) = (start..=last).find(|&n| matches(pixels, n)) else {
            if frames.is_empty() {
                continue;
            }
            bail!("unrecognized or regressing grid at {displayed} after {start}");
        };
        if let Some(previous) = frames.last() {
            if sample == previous.sample {
                continue;
            }
            ensure!(displayed > previous.displayed, "nonmonotonic presentation");
        }
        ensure!(displayed <= received, "future presentation");
        frames.push(Frame {
            sample,
            displayed,
            received,
        });
    }
    Ok(frames)
}

#[derive(Debug, Serialize)]
pub struct Stream {
    pub releases: Vec<u64>,
    pub frames: Vec<Frame>,
    pub window_ms: f64,
    pub updates_per_second: f64,
    pub skipped: usize,
    pub tail_ms: f64,
    pub max_gap_ms: f64,
}

pub fn stream(
    releases: Vec<u64>,
    frames: Vec<Frame>,
    offset: u32,
    rate: u32,
    tick_ns: f64,
) -> Result<Stream> {
    ensure!(
        rate > 0 && tick_ns.is_finite() && tick_ns > 0.0,
        "invalid timing"
    );
    let first = *releases.first().context("no inputs")?;
    let last = *releases.last().unwrap();
    let finish = frames.last().context("no updates")?;
    ensure!(
        finish.sample == offset + releases.len() as u32,
        "missing final update"
    );
    let mut previous = offset;
    let mut gap = 0;
    let mut at = first;
    for frame in &frames {
        ensure!(
            frame.sample > previous && frame.displayed > at,
            "out of order frame"
        );
        let input = *releases
            .get((frame.sample - offset - 1) as usize)
            .context("sample exceeds inputs")?;
        ensure!(frame.displayed >= input, "sample predates release");
        gap = gap.max(frame.displayed - at);
        at = frame.displayed;
        previous = frame.sample;
    }
    let input_ms = releases.len() as f64 * 1e3 / f64::from(rate);
    let window_ms = input_ms.max((at - first) as f64 * tick_ns / 1e6);
    Ok(Stream {
        window_ms,
        updates_per_second: frames.len() as f64 * 1e3 / window_ms,
        skipped: releases.len() - frames.len(),
        tail_ms: (at - last) as f64 * tick_ns / 1e6,
        max_gap_ms: gap as f64 * tick_ns / 1e6,
        releases,
        frames,
    })
}

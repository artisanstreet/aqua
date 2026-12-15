use scene::{level, COLUMNS, SCALE, SERVICES};
use ui_bench_macos::{identify, stream, Frame, RECORD};

fn record(sample: u32, at: u64) -> Vec<u8> {
    let mut bytes = at.to_le_bytes().to_vec();
    bytes.extend((at + 1).to_le_bytes());
    bytes.extend(0u64.to_le_bytes());
    for row in 0..SERVICES.len() as u32 {
        for col in 0..COLUMNS {
            bytes.extend((0xff000000 | SCALE[level(row, col, sample)]).to_le_bytes());
        }
    }
    bytes
}

#[test]
fn counts_new_grids_and_ignores_incomplete_writes() {
    let bytes = [
        vec![0; RECORD],
        record(0, 12),
        record(0, 14),
        record(3, 24),
        vec![0; 18],
    ]
    .concat();
    let frames = identify(&bytes, 0, 4).unwrap();
    assert_eq!(
        frames
            .iter()
            .map(|f| (f.sample, f.displayed))
            .collect::<Vec<_>>(),
        [(0, 12), (3, 24)]
    );
}

#[test]
fn skips_partial_startup_but_rejects_disappearing_text() {
    let mut blank = record(0, 12);
    blank[22] = 1;
    let frames = identify(&[blank.clone(), record(0, 14)].concat(), 0, 1).unwrap();
    assert_eq!(frames[0].displayed, 14);
    assert!(identify(&[record(0, 10), blank].concat(), 0, 1).is_err());
}

#[test]
fn rejects_mixed_frames_and_regressing_samples() {
    let mut pixels = record(1, 20);
    pixels[RECORD - 4] ^= 128;
    for bad in [pixels, record(0, 22), record(2, 9)] {
        assert!(identify(&[record(1, 10), bad].concat(), 1, 3).is_err());
    }
}

fn frame(sample: u32, displayed: u64) -> Frame {
    Frame {
        sample,
        displayed,
        received: displayed + 3,
    }
}

#[test]
fn counts_skips_and_drain_after_the_last_input() {
    let report = stream(
        vec![100, 110, 120],
        vec![frame(5, 112), frame(6, 140)],
        3,
        100,
        1e6,
    )
    .unwrap();
    assert_eq!(report.updates_per_second, 50.0);
    assert_eq!(report.skipped, 1);
    assert_eq!(report.max_gap_ms, 28.0);
    assert_eq!(report.tail_ms, 20.0);
}

#[test]
fn an_early_last_update_does_not_shorten_the_input_window() {
    let report = stream(
        vec![100, 110],
        vec![frame(1, 101), frame(2, 111)],
        0,
        100,
        1e6,
    )
    .unwrap();
    assert_eq!(report.window_ms, 20.0);
    assert_eq!(report.updates_per_second, 100.0);
    assert_eq!(report.tail_ms, 1.0);
}

#[test]
fn rejects_missing_inputs_and_impossible_timestamps() {
    for frames in [
        vec![frame(1, 15)],
        vec![frame(2, 19)],
        vec![frame(3, 21), frame(2, 22)],
    ] {
        assert!(stream(vec![10, 20], frames, 0, 100, 1.0).is_err());
    }
}

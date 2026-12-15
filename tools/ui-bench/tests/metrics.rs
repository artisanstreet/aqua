use fakeland::{Environment, Event, Trace};
use fakeland_trace::TraceHeader;
use fakeland_types::{ProcessId, Timestamp};
use ui_bench::metrics::{delivery, percentile, usage, StreamEnd};

fn trace(samples: &[(u64, u64, u64)]) -> Trace {
    let mut trace = Trace::new(TraceHeader::new(
        Environment::default(),
        vec![],
        Timestamp::ZERO,
    ));
    for &(time, cpu, memory) in samples {
        trace.push(
            Timestamp(time),
            Event::ProcessDetail {
                pid: ProcessId(1),
                cpu_ns_total: cpu,
                ctx_switches_total: 0,
                pss_bytes: Some(memory * 524288),
                private_bytes: None,
                swap_bytes: Some(memory * 262144),
                hwm_bytes: None,
            },
        );
        trace.push(
            Timestamp(time),
            Event::ProcessSample {
                pid: ProcessId(1),
                cpu_percent: 0.0,
                rss_bytes: memory * 1048576,
                threads: 5,
            },
        );
    }
    trace
}

#[test]
fn uses_elapsed_time_and_only_samples_inside_the_phase() {
    let data = trace(&[
        (1, 5, 400),
        (10, 25, 12),
        (20, 32, 28),
        (110, 175, 18),
        (120, 180, 68),
    ]);
    let phase = usage(&data, 2, Timestamp(10), Timestamp(110)).unwrap();
    assert_eq!(phase.cpu_percent, 150.0);
    assert_eq!(phase.rss_mib, 18.0);
    assert_eq!(phase.pss_mib, 9.0);
    assert_eq!(phase.peak_rss_mib, 28.0);
    assert_eq!(phase.peak_swap_mib, 7.0);
    assert!(usage(&data, 2, Timestamp(11), Timestamp(100)).is_err());
}

#[test]
fn rejects_a_cpu_counter_reset() {
    let data = trace(&[(10, 25, 12), (20, 4, 28), (30, 50, 12)]);
    assert!(usage(&data, 1, Timestamp(0), Timestamp(30)).is_err());
}

#[test]
fn interpolates_between_ranks_without_losing_repeats() {
    let values = [25.0, 4.0, 12.0, 4.0];
    assert_eq!(percentile(values, 0.5), 8.0);
    assert!((percentile(values, 0.95) - 23.05).abs() < 1e-8);
}

fn updates(samples: &[u32]) -> (Trace, fakeland::FrameCapture) {
    use fakeland::{CaptureSpec, CapturedFrame, FrameCapture, Image, WindowRef};
    use fakeland_trace::event::{BufferInfo, BufferKind, InputKind, InputSource, SyncKind};
    use fakeland_types::{
        BufferId, CommitId, InputEventId, Nanos, OutputId, Rect, SurfaceId, WindowId,
    };

    let mut trace = trace(&[]);
    let surface = SurfaceId(1);
    for (id, ms) in [0, 1, 10, 11, 20, 21].into_iter().enumerate() {
        trace.push(
            Timestamp(ms * 1_000_000),
            Event::InputSent {
                id: InputEventId(id as u64),
                kind: InputKind::PointerButton,
                surface: Some(surface),
                x: None,
                y: None,
                detail: String::new(),
                source: InputSource::Api,
            },
        );
    }
    let mut capture = FrameCapture {
        spec: CaptureSpec::every_presented(WindowRef::Focused),
        frames: Vec::new(),
        dropped: 0,
        cost: Nanos::ZERO,
    };
    for (index, &sample) in samples.iter().enumerate() {
        let seq = index as u64;
        let commit = CommitId(seq);
        let submitted = Timestamp(5_000_000 + 10_000_000 * seq);
        let ideal = submitted - Nanos::from_millis(1);
        trace.push(
            submitted,
            Event::Commit {
                surface,
                commit,
                buffer: Some(BufferInfo {
                    id: BufferId(seq),
                    kind: BufferKind::Shm,
                    format: 0,
                    modifier: None,
                    width: 1024,
                    height: 720,
                    scale: 1.0,
                    viewport: None,
                }),
                damage: Vec::new(),
                frame_callback: false,
                presentation_feedback: false,
                sync: SyncKind::None,
                fifo_barrier: false,
                fifo_wait: false,
                target: None,
                configure_serial: None,
                detached: false,
            },
        );
        trace.push(
            submitted + Nanos::from_millis(2),
            Event::Presented {
                surface,
                commit,
                seq,
                output: OutputId(1),
                time: ideal,
                refresh: None,
                flags: 0,
            },
        );
        let mut image = Image::new(scene::STEP_X * scene::COLUMNS, 1);
        for column in 0..scene::COLUMNS {
            let [_, r, g, b] = scene::SCALE[scene::level(0, column, sample)].to_be_bytes();
            image.set_pixel(column * scene::STEP_X + 5, 0, [r, g, b, 255]);
        }
        capture.frames.push(CapturedFrame {
            commit,
            surface,
            window: WindowId(1),
            time: submitted + Nanos::from_millis(3),
            presented: Some(ideal),
            seq: Some(seq),
            region: Rect::new(0, 0, 624, 1),
            image,
            scale: 1.0,
        });
    }
    trace.records.sort_by_key(|record| record.t);
    (trace, capture)
}

#[test]
fn finishes_after_the_final_sample_is_presented_and_its_readback_can_run() {
    let (trace, _) = updates(&[1, 2, 3]);
    let mut end = StreamEnd::InputEdges(6);
    let mut checked = 0;
    for record in &trace.records {
        end = end.observe(&record.event, || {
            checked += 1;
            false
        });
    }
    assert_eq!(checked, 1);
    assert_eq!(end, StreamEnd::FinalSample);
    let vblank = |seq, dropped| Event::Vblank {
        seq,
        output: fakeland_types::OutputId(1),
        ideal: Timestamp::ZERO,
        woke: Timestamp::ZERO,
        dropped,
    };
    assert_eq!(
        end.observe(&vblank(2, false), || true),
        StreamEnd::FinalSample
    );
    let last = &trace.records.last().unwrap().event;
    let readback = end.observe(last, || true);
    assert_eq!(readback, StreamEnd::Readback(2));
    assert_eq!(readback.observe(&vblank(2, false), || true), readback);
    assert_eq!(readback.observe(&vblank(3, true), || true), readback);
    assert_eq!(
        readback.observe(&vblank(4, false), || false),
        StreamEnd::Complete
    );
}

#[test]
fn counts_distinct_presentations_and_times_the_correct_release_when_frames_merge() {
    let (trace, capture) = updates(&[51, 51, 53]);
    let result = ui_bench::metrics::frames(&trace, capture, 50, 3, 25.0).unwrap();
    assert_eq!(result.samples, [51, 53]);
    assert!(!result.is_isolated());
    assert_eq!(result.released_us, [1000, 11000, 21000]);
    assert_eq!(result.input_to_commit_us, [4000, 4000]);
    assert_eq!(result.input_to_present_us, [6000, 6000]);
    assert_eq!(result.elapsed_ms, 27.0);
    assert_eq!(result.final_update_ms(), 6.0);
    assert_eq!(result.intervals().collect::<Vec<_>>(), [20.0]);
}

#[test]
fn pools_request_deadlines_across_trials_but_computes_cpu_cost_per_trial() {
    let (trace, capture) = updates(&[1, 1, 3]);
    let mut merged = ui_bench::metrics::frames(&trace, capture, 0, 3, 25.0).unwrap();
    let (trace, capture) = updates(&[1, 2, 3]);
    let mut complete = ui_bench::metrics::frames(&trace, capture, 0, 3, 30.0).unwrap();
    merged.input_to_present_us = vec![4166, 4167];
    complete.input_to_present_us = vec![8333, 8334, 3000];
    let summary = delivery(240, [(&merged, 100.0), (&complete, 50.0)]).unwrap();
    assert_eq!(summary.requested, 6);
    assert_eq!(summary.displayed, 5);
    assert_eq!(summary.within_one_period, 2);
    assert_eq!(summary.within_two_periods, 4);
    assert!((summary.median_cpu_ms_per_update - 9.25).abs() < 1e-8);
}

#[test]
fn counts_the_whole_input_interval_even_when_the_last_display_lands_early() {
    let (trace, capture) = updates(&[1, 2, 3]);
    let result = ui_bench::metrics::frames(&trace, capture, 0, 3, 30.0).unwrap();
    assert_eq!(result.fps(), 100.0);
    assert!(result.is_isolated());
    assert_eq!(
        result
            .last_display
            .since(result.first_input)
            .as_millis_f64(),
        27.0
    );
}

#[test]
fn detects_a_new_press_before_the_previous_response_even_when_both_are_shown() {
    let (mut trace, capture) = updates(&[1, 2, 3]);
    let press = trace
        .records
        .iter_mut()
        .find(|r| r.t == Timestamp(10_000_000))
        .unwrap();
    press.t = Timestamp(6_000_000);
    trace.records.sort_by_key(|record| record.t);
    let result = ui_bench::metrics::frames(&trace, capture, 0, 3, 30.0).unwrap();
    assert!(!result.is_isolated());
}

#[test]
fn rejects_lost_capture_data_unfinished_streams_and_frames_before_their_input() {
    let (trace, mut capture) = updates(&[1, 2, 3]);
    capture.dropped = 1;
    assert!(ui_bench::metrics::frames(&trace, capture, 0, 3, 30.0).is_err());
    for samples in [&[1, 2][..], &[1, 3][..]] {
        let (trace, capture) = updates(samples);
        assert!(ui_bench::metrics::frames(&trace, capture, 0, 3, 30.0).is_err());
    }
}

#![cfg(any(target_os = "macos", target_os = "ios"))]

mod support;

use aqua_gpu_metal::scene::{OffscreenBackend, OffscreenOptions, SurfaceFormat};
use aqua_gpu_ref::conformance::{cases, Case};
use aqua_protocol::{FrameInputs, GpuBackend, GpuReadback, SurfacePixels, SurfaceTarget};

const CASES: [&str; 3] = [
    "rounded_clip_glyphs_and_image",
    "explicit_clear_before_backdrop_read",
    "rounded_clip_inside_opacity_group",
];

fn chosen() -> Vec<Case> {
    cases()
        .into_iter()
        .filter(|case| CASES.contains(&case.name.as_str()))
        .collect()
}

fn open(cache: Option<Vec<u8>>) -> Option<OffscreenBackend> {
    support::open_with(OffscreenOptions {
        format: SurfaceFormat::Rgba16Float,
        pipeline_cache: cache,
        ..OffscreenOptions::default()
    })
}

fn shader_validation() -> bool {
    std::env::var_os("MTL_SHADER_VALIDATION").is_some_and(|value| value == "1")
}

fn render_all(backend: &mut OffscreenBackend, cases: &[Case]) -> Vec<SurfacePixels> {
    cases
        .iter()
        .map(|case| {
            let surface = backend
                .create_surface(SurfaceTarget::Offscreen(case.plan.extent))
                .expect("surface");
            backend.upload(case.uploads.clone()).expect("upload");
            backend
                .execute(&case.plan, &FrameInputs::new(surface))
                .expect("execute");
            backend.read_surface(surface).expect("readback")
        })
        .collect()
}

#[test]
fn a_saved_cache_loads_every_used_pipeline_before_the_first_frame() {
    let cases = chosen();
    assert_eq!(cases.len(), CASES.len());
    let Some(mut cold) = open(None) else {
        return;
    };
    let expected = render_all(&mut cold, &cases);
    assert!(
        !cold.late_pipelines().is_empty(),
        "a cold start builds some pipelines late"
    );
    assert_eq!(
        cold.pipeline_stats().loaded,
        0,
        "a cold start loads nothing"
    );
    let saved = cold.pipeline_revision();
    assert!(saved > 0, "a cold start has pipelines to save");
    let cache = cold.pipeline_cache();
    render_all(&mut cold, &cases);
    assert_eq!(
        cold.pipeline_revision(),
        saved,
        "drawing with the same pipelines leaves nothing to save"
    );
    assert_eq!(
        cold.pipeline_cache(),
        cache,
        "an unchanged cache serializes to the same bytes"
    );
    assert!(cache.starts_with(b"AQH1"), "the cache is the AQH1 hint");
    drop(cold);

    let mut warm = open(Some(cache.clone())).expect("the device opened once already");
    assert_eq!(render_all(&mut warm, &cases), expected);
    assert!(
        warm.late_pipelines().is_empty(),
        "late after a warm start: {:?}",
        warm.late_pipelines()
    );
    if cfg!(target_abi = "sim") {
        let stats = warm.pipeline_stats();
        assert_eq!(stats.loaded, 0);
        assert!(stats.compiled > 0);
        assert_eq!(warm.pipeline_cache(), cache);
    } else if shader_validation() {
        eprintln!(
            "SKIP-SHADER-VALIDATION: Metal instruments every pipeline and reads none from an archive"
        );
    } else {
        let stats = warm.pipeline_stats();
        assert_eq!(
            (stats.loaded > 0, stats.compiled),
            (true, 0),
            "a warm start takes every pipeline from the archive: {stats:?}"
        );
        assert_eq!(
            warm.pipeline_cache(),
            cache,
            "a warm start that compiled nothing keeps the saved cache"
        );
        assert_eq!(
            warm.pipeline_revision(),
            0,
            "a warm start that compiled nothing has nothing to save"
        );
    }
    support::assert_clean(&warm);
}

#[test]
fn a_corrupt_cache_or_a_hint_naming_unknown_pipelines_is_ignored() {
    let cases = chosen();
    let Some(mut cold) = open(None) else {
        return;
    };
    let expected = render_all(&mut cold, &cases);
    drop(cold);
    let mut foreign = b"AQH1".to_vec();
    let names = b"Quad\n+Raytrace";
    foreign.extend_from_slice(&(names.len() as u32).to_le_bytes());
    foreign.extend_from_slice(names);
    foreign.extend_from_slice(&[0x5a; 64]);
    for cache in [b"not a pipeline cache".to_vec(), foreign] {
        let mut backend = open(Some(cache)).expect("the device opened once already");
        assert_eq!(render_all(&mut backend, &cases), expected);
        support::assert_clean(&backend);
    }
}

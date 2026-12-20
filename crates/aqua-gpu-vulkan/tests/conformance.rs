#![cfg(target_os = "linux")]

mod support;

use aqua_gpu_ref::conformance::suite::UNSUPPORTED_MARKER;
use aqua_gpu_ref::conformance::{
    all_cases, requirements, run_suite, Outcome, Requirement, SuiteConfig, Tolerance,
};
use aqua_gpu_ref::RefBackend;
use aqua_gpu_vulkan::hal::Binding;
use aqua_gpu_vulkan::scene::{
    AdapterPreference, Descriptors, LoadError, OffscreenBackend, OffscreenOptions, ShaderCompiler,
    SurfaceFormat,
};

const EIGHT_BIT: Tolerance = Tolerance {
    interior: 6,
    soft: 16,
    edge: 64,
    edge_band: 2,
};

fn fuzz_count() -> usize {
    std::env::var("AQUA_CONFORMANCE_FUZZ")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(SuiteConfig::default().fuzz_count)
}

fn run(mut backend: OffscreenBackend, tolerance: Tolerance) {
    let info = backend.device_info().clone();
    eprintln!(
        "adapter={} kind={:?} binding={:?} budget={}",
        info.name, info.kind, info.binding, info.memory_budget
    );
    let mut reference = RefBackend::new();
    let config = SuiteConfig {
        tolerance,
        fuzz_count: fuzz_count(),
        ..SuiteConfig::default()
    };
    let report = run_suite(&mut reference, &mut backend, &config);
    eprintln!("{report}");
    let skipped: Vec<String> = report
        .cases
        .iter()
        .filter_map(|case| match &case.outcome {
            Outcome::Unsupported(reason) => Some(format!("{}: {reason}", case.name)),
            _ => None,
        })
        .collect();
    assert!(
        skipped.is_empty(),
        "no case may be skipped:\n{}",
        skipped.join("\n")
    );
    assert!(report.passed(), "{}", report.failures().join("\n"));
    support::assert_clean(&backend);
}

#[test]
fn software_float_surface_matches_reference() {
    if let Some(backend) = support::open(AdapterPreference::Software, SurfaceFormat::Rgba16Float)
        .and_then(support::compiling)
    {
        run(backend, Tolerance::default());
    }
}

#[test]
fn software_eight_bit_surface_matches_reference() {
    if let Some(backend) = support::open(AdapterPreference::Software, SurfaceFormat::Bgra8Unorm)
        .and_then(support::compiling)
    {
        run(backend, EIGHT_BIT);
    }
}

#[test]
fn without_push_descriptors_the_pool_path_matches_reference() {
    let options = OffscreenOptions {
        device: support::options(AdapterPreference::Software, Descriptors::Pool),
        format: SurfaceFormat::Rgba16Float,
        ..OffscreenOptions::default()
    };
    if let Some(backend) = support::open_with(options).and_then(support::compiling) {
        assert_eq!(backend.device_info().binding, Binding::Pool);
        run(backend, Tolerance::default());
    }
}

#[test]
fn hardware_float_surface_matches_reference() {
    if let Some(backend) = support::open(AdapterPreference::Hardware, SurfaceFormat::Rgba16Float)
        .and_then(support::compiling)
    {
        run(backend, Tolerance::default());
    }
}

#[test]
fn hardware_eight_bit_surface_matches_reference() {
    if let Some(backend) = support::open(AdapterPreference::Hardware, SurfaceFormat::Bgra8Unorm)
        .and_then(support::compiling)
    {
        run(backend, EIGHT_BIT);
    }
}

fn shipped(preference: AdapterPreference, format: SurfaceFormat) -> Option<OffscreenBackend> {
    let backend = support::open_with(OffscreenOptions {
        device: support::options(preference, Descriptors::Automatic),
        format,
        compiler: ShaderCompiler::Disabled,
        ..OffscreenOptions::default()
    })?;
    assert!(
        matches!(
            backend.runtime_compiler().error(),
            Some(LoadError::Disabled)
        ),
        "the shipped configuration loads no runtime compiler"
    );
    Some(backend)
}

fn run_shipped(mut backend: OffscreenBackend, tolerance: Tolerance) {
    let mut reference = RefBackend::new();
    let config = SuiteConfig {
        tolerance,
        fuzz_count: fuzz_count(),
        tolerate_unsupported: true,
        ..SuiteConfig::default()
    };
    let runtime_custom: Vec<String> = all_cases(&config)
        .into_iter()
        .filter(|case| requirements(&case.plan).contains(&Requirement::CustomPasses))
        .map(|case| case.name)
        .collect();
    let report = run_suite(&mut reference, &mut backend, &config);
    eprintln!("{report}");
    let unsupported: Vec<(String, String)> = report
        .cases
        .iter()
        .filter_map(|case| match &case.outcome {
            Outcome::Unsupported(reason) => Some((case.name.clone(), reason.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        unsupported
            .iter()
            .map(|(name, _)| name.clone())
            .collect::<Vec<_>>(),
        runtime_custom,
        "without the runtime compiler exactly the runtime HLSL custom passes are unsupported"
    );
    for (name, reason) in &unsupported {
        assert!(
            reason.contains(UNSUPPORTED_MARKER) && reason.contains("custom passes"),
            "{name} names the missing custom pass support: {reason}"
        );
    }
    assert!(
        report.cases.iter().all(|case| case.passed()),
        "{}",
        report.failures().join("\n")
    );
    let blocked: Vec<&str> = report
        .contract
        .iter()
        .filter_map(|check| match &check.failure {
            None => None,
            Some(failure) if failure.contains(UNSUPPORTED_MARKER) => Some(check.name),
            Some(failure) => panic!("contract {} failed: {failure}", check.name),
        })
        .collect();
    eprintln!("contract checks that stop at a runtime HLSL custom pass: {blocked:?}");
    support::assert_clean(&backend);
}

#[test]
fn shipped_software_float_surface_matches_reference_without_the_runtime_compiler() {
    if let Some(backend) = shipped(AdapterPreference::Software, SurfaceFormat::Rgba16Float) {
        run_shipped(backend, Tolerance::default());
    }
}

#[test]
fn shipped_software_eight_bit_surface_matches_reference_without_the_runtime_compiler() {
    if let Some(backend) = shipped(AdapterPreference::Software, SurfaceFormat::Bgra8Unorm) {
        run_shipped(backend, EIGHT_BIT);
    }
}

#[test]
fn shipped_hardware_float_surface_matches_reference_without_the_runtime_compiler() {
    if let Some(backend) = shipped(AdapterPreference::Hardware, SurfaceFormat::Rgba16Float) {
        run_shipped(backend, Tolerance::default());
    }
}

#[test]
fn shipped_hardware_eight_bit_surface_matches_reference_without_the_runtime_compiler() {
    if let Some(backend) = shipped(AdapterPreference::Hardware, SurfaceFormat::Bgra8Unorm) {
        run_shipped(backend, EIGHT_BIT);
    }
}

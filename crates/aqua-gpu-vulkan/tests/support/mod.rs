use aqua_gpu_vulkan::hal::Error as DeviceError;
use aqua_gpu_vulkan::scene::{
    AdapterPreference, Descriptors, DeviceOptions, Error, OffscreenBackend, OffscreenOptions,
    SurfaceFormat, Validation, LIBRARY,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Requirement {
    Optional,
    Software,
    Every,
}

fn requirement() -> Requirement {
    match std::env::var("AQUA_REQUIRE_GPU") {
        Err(std::env::VarError::NotPresent) => Requirement::Optional,
        Ok(value) => match value.as_str() {
            "" | "0" => Requirement::Optional,
            "software" => Requirement::Software,
            "1" => Requirement::Every,
            other => panic!("AQUA_REQUIRE_GPU must be 0, software or 1, not {other:?}"),
        },
        Err(error) => panic!("AQUA_REQUIRE_GPU is unreadable: {error}"),
    }
}

fn required() -> bool {
    requirement() != Requirement::Optional
}

fn demands(requirement: Requirement, preference: &AdapterPreference) -> bool {
    match (requirement, preference) {
        (Requirement::Optional, _) => false,
        (Requirement::Every, _) => true,
        (Requirement::Software, AdapterPreference::Software | AdapterPreference::Any) => true,
        (Requirement::Software, AdapterPreference::Hardware | AdapterPreference::Named(_)) => false,
    }
}

#[allow(dead_code)]
pub fn options(preference: AdapterPreference, descriptors: Descriptors) -> DeviceOptions {
    DeviceOptions {
        preference,
        validation: Validation::On,
        descriptors,
    }
}

#[allow(dead_code)]
pub fn open_with(options: OffscreenOptions) -> Option<OffscreenBackend> {
    let preference = options.device.preference.clone();
    match OffscreenBackend::new(options) {
        Ok(backend) => Some(backend),
        Err(Error::Device(
            error @ (DeviceError::NoAdapter { .. }
            | DeviceError::Loader(_)
            | DeviceError::MissingLayer { .. }),
        )) => {
            eprintln!("SKIP-NO-ADAPTER: {preference:?}: {error}");
            let requirement = requirement();
            assert!(
                !demands(requirement, &preference),
                "AQUA_REQUIRE_GPU demands {requirement:?} adapters but {preference:?} is unavailable: {error}"
            );
            None
        }
        Err(error) => panic!("{preference:?} backend failed to start: {error}"),
    }
}

#[allow(dead_code)]
pub fn open(preference: AdapterPreference, format: SurfaceFormat) -> Option<OffscreenBackend> {
    open_with(OffscreenOptions {
        device: options(preference, Descriptors::Automatic),
        format,
        ..OffscreenOptions::default()
    })
}

#[allow(dead_code)]
pub fn compiling(backend: OffscreenBackend) -> Option<OffscreenBackend> {
    match backend.runtime_compiler().error() {
        None => Some(backend),
        Some(error) => {
            eprintln!("SKIP-NO-DXCOMPILER: {error}");
            assert!(
                !required(),
                "AQUA_REQUIRE_GPU demands the runtime compiler but {LIBRARY} is unavailable: {error}"
            );
            None
        }
    }
}

#[allow(dead_code)]
pub fn assert_clean(backend: &OffscreenBackend) {
    assert!(backend.validating(), "the validation layer is active");
    let errors = backend.validation_errors();
    assert!(
        errors.is_empty(),
        "{} validation errors, first: {}",
        errors.len(),
        errors
            .iter()
            .take(5)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
}

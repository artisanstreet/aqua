use aqua_gpu_vulkan::hal::selection::{
    choose, parse_preference, Adapter, AdapterId, AdapterPreference, Candidate, Fitness,
};

fn candidate(id: u8, name: &str, kind: Adapter, fitness: Fitness) -> Candidate {
    Candidate {
        id: AdapterId([id; 16]),
        name: name.into(),
        kind,
        fitness,
    }
}

fn machine() -> Vec<Candidate> {
    vec![
        candidate(1, "llvmpipe (LLVM 21)", Adapter::Software, Fitness::Usable),
        candidate(
            2,
            "Microsoft Direct3D12 (dzn)",
            Adapter::Discrete,
            Fitness::Lacks("Vulkan 1.3"),
        ),
        candidate(3, "Intel Arc A380", Adapter::Integrated, Fitness::Usable),
        candidate(
            4,
            "AMD Radeon RX 9070 XT",
            Adapter::Discrete,
            Fitness::Usable,
        ),
    ]
}

#[test]
fn any_prefers_a_discrete_gpu_and_never_picks_an_unusable_device() {
    assert_eq!(choose(&AdapterPreference::Any, &machine()), Some(3));
    assert_eq!(
        choose(&AdapterPreference::Hardware, &machine()[..3]),
        Some(2)
    );
    assert_eq!(choose(&parse_preference("dzn"), &machine()), None);
}

#[test]
fn software_and_named_preferences_select_their_device_case_insensitively() {
    assert_eq!(choose(&parse_preference("software"), &machine()), Some(0));
    assert_eq!(choose(&parse_preference(" Radeon "), &machine()), Some(3));
    assert_eq!(
        choose(&AdapterPreference::Named("LLVMPIPE".into()), &machine()),
        Some(0)
    );
    assert_eq!(choose(&AdapterPreference::Hardware, &machine()[..2]), None);
}

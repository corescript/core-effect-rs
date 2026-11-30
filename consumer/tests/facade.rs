//! `core_effect` re-exports the workspace crates; these paths are its contract.

#[test]
fn facade_reaches_each_crate_through_its_documented_path() {
    assert_eq!(core_effect::rt::version(), effect_rt::version());
    assert_eq!(core_effect::std::runtime_version(), effect_std::runtime_version());
    assert_eq!(core_effect::runtime_version(), effect_std::runtime_version());
}

#[cfg(feature = "testing")]
#[test]
fn testing_feature_reaches_effect_testing() {
    assert_eq!(
        core_effect::testing::tested_runtime_version(),
        effect_testing::tested_runtime_version()
    );
}

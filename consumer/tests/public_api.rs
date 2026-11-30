#[test]
fn workspace_crates_are_consumable_from_packaged_archives() {
    let rt_version = effect_rt::version();
    assert!(!rt_version.is_empty());
    assert_eq!(effect_std::runtime_version(), rt_version);
    assert_eq!(effect_std::runtime::version(), rt_version);
    assert_eq!(effect_testing::tested_runtime_version(), rt_version);
}

/// Each file in `ui/` breaks one compile-time guarantee; its `.stderr` is the error `rustc`
/// reports.
#[test]
fn requirement_violations_do_not_compile() {
    trybuild::TestCases::new().compile_fail("tests/macros/ui/*.rs");
}

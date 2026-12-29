const ALONE: &str = "HERONITE_TEST_ALONE";

/// Runs the calling test, `name` (`module::test`), in a process of its own:
/// for one that changes something the other tests share. False in the shared
/// process, once that run passed: the test then returns.
///
/// ```ignore
/// if !heronite_testing::alone(concat!(module_path!(), "::the_test")) {
///     return;
/// }
/// ```
pub fn alone(name: &str) -> bool {
    // `module_path!` starts with the crate, the test's name does not.
    let name = name.split_once("::").map_or(name, |(_, rest)| rest);
    if std::env::var_os(ALONE).is_some_and(|n| n == *name) {
        return true;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture"])
        .env(ALONE, name)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && text.contains("1 passed"), "{name}, alone:\n{text}{}", String::from_utf8_lossy(&out.stderr));
    false
}

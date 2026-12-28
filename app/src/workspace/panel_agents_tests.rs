use super::*;

#[test]
fn panels_spec_runs_this_binary_with_panels_mcp() {
    let spec = panels_spec().expect("the test binary has a path");
    assert_eq!(spec.name, "lazy-terminal-panels");
    assert_eq!(
        std::path::PathBuf::from(&spec.command),
        std::env::current_exe().unwrap()
    );
    assert_eq!(spec.args, ["panels-mcp"]);
}

#[test]
fn spec_for_exe_rejects_a_path_that_is_not_utf8() {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt as _;
        let path = Path::new(std::ffi::OsStr::from_bytes(b"/tmp/\xff/lt"));
        assert_eq!(spec_for_exe("name", "subcommand", path), None);
    }
}

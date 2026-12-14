//! The output contract of the top-level `unity-toolkit` command line:
//! stdout is data only, help and errors are human text on stderr, `--json`
//! works on either side of the subcommand, and failures leave the marker
//! on stdout with the envelope on stderr.

use std::process::{Command, Output};

fn unity(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_unity-toolkit"))
        .args(args)
        .output()
        .expect("run unity-toolkit")
}

#[test]
fn help_is_human_text_on_stderr() {
    let out = unity(&["--help"]);
    assert!(out.status.success());
    assert!(out.stdout.is_empty(), "stdout stays empty for help");
    assert!(String::from_utf8_lossy(&out.stderr).contains("unity-toolkit"));
}

#[test]
fn json_usage_failure_leaves_marker_and_envelope() {
    // A bad flag value is a usage failure (exit 2), whichever side of the
    // subcommand `--json` is on.
    for args in [
        &["--json", "render", "--shader", "bogus", "x.vrca"][..],
        &["render", "--json", "--shader", "bogus", "x.vrca"][..],
    ] {
        let out = unity(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "{\"error\":\"please read stderr\"}\n"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("\"kind\":\"usage\""), "{stderr}");
        assert!(stderr.contains("\"command\":\"render\""), "{stderr}");
    }
}

#[test]
fn plain_failure_keeps_stdout_empty() {
    let out = unity(&["render", "--shader", "bogus", "x.vrca"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("error: "));
}

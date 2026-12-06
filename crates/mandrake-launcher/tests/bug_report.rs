use std::path::PathBuf;

#[cfg(unix)]
use mandrake_launcher::launch::{LaunchCommand, run_mandrake_from_launcher};
use mandrake_launcher::parse_cli;
use mandrake_launcher::theme::LauncherTheme;

#[test]
fn parse_cli_supports_report_crash_and_rejects_missing_path() {
    let parsed = parse_cli([
        "mandrake-launcher".to_owned(),
        "--theme".to_owned(),
        "dark".to_owned(),
        "--report-crash".to_owned(),
        "/tmp/pending-123.json".to_owned(),
    ])
    .expect("parse --report-crash");
    assert_eq!(parsed.theme, Some(LauncherTheme::Dark));
    assert_eq!(
        parsed.report_crash,
        Some(PathBuf::from("/tmp/pending-123.json"))
    );

    let err = parse_cli(["mandrake-launcher".to_owned(), "--report-crash".to_owned()])
        .expect_err("missing path must error");
    assert!(err.contains("--report-crash"));
}

#[test]
fn run_mandrake_from_launcher_sets_launched_by_launcher_env() {
    #[cfg(unix)]
    {
        let cmd = LaunchCommand {
            program: PathBuf::from("sh"),
            args: vec![
                std::ffi::OsString::from("-c"),
                std::ffi::OsString::from("echo \"BY=$MANDRAKE_LAUNCHED_BY_LAUNCHER\" >&2; exit 0"),
            ],
        };
        let outcome = run_mandrake_from_launcher(&cmd);
        assert!(outcome.success);
        assert_eq!(outcome.exit_code, Some(0));
        assert_eq!(outcome.stderr_tail, "BY=1");
    }
}

use std::process::Command;

#[test]
fn deprecated_command_forwards_arguments_and_exit_status() {
    for args in [
        &["--version"][..],
        &["help", "schedules"],
        &["--not-a-real-option"],
    ] {
        let canonical = Command::new(env!("CARGO_BIN_EXE_mitsuro"))
            .args(args)
            .output()
            .expect("run canonical CLI");
        let compat = Command::new(env!("CARGO_BIN_EXE_krusty"))
            .args(args)
            .output()
            .expect("run command bridge");
        assert_eq!(compat.status, canonical.status);
        assert_eq!(compat.stdout, canonical.stdout);
        assert!(compat.stderr.ends_with(&canonical.stderr));
    }
}

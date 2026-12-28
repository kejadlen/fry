//! How the built binary reports its command line.

use assert_cmd::Command;
use assert_cmd::cargo::cargo_bin_cmd;
use predicates::prelude::*;
use predicates::str::contains;

fn fry() -> Command {
    cargo_bin_cmd!("fry")
}

#[test]
fn help_exits_0_and_lists_every_option() {
    for flag in ["--help", "-h"] {
        let mut assert = fry().arg(flag).assert().code(0);
        for option in [
            "-q, --query <TEXT>",
            "-0, --read0",
            "-k, --keyed",
            "-e, --exact",
            "--order <ORDER>",
            "rank, input",
            "--frecency <SCOPE>",
            "cwd, all",
            "--header <TEXT>",
            "--preview <CMD>",
            "--accept <KEYS>",
        ] {
            assert = assert.stdout(contains(option));
        }
    }
}

#[test]
fn usage_errors_exit_2_and_explain_on_stderr() {
    let cases: [(&[&str], &str); 8] = [
        (&["--nope"], "--nope"),
        (&["extra"], "extra"),
        (&["--query"], "--query <TEXT>"),
        (&["--order", "score"], "rank, input"),
        (&["--frecency"], "--frecency <SCOPE>"),
        (&["--frecency", "here"], "cwd, all"),
        (&["--accept", "ctrl-nope"], "unknown --accept key name"),
        (&["--accept", "ctrl-n"], "already moves down"),
    ];

    for (args, message) in cases {
        fry()
            .args(args)
            .assert()
            .code(2)
            .stdout(predicate::str::is_empty())
            .stderr(contains(message));
    }
}

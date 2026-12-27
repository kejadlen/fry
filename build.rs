//! Sets `FRY_VERSION`, which `fry --version` prints. The release workflow
//! exports it. Any other build makes one from the date and the jj change.

use std::process::Command;

fn main() {
    let version = std::env::var("FRY_VERSION").unwrap_or_else(|_| {
        let date = output("date", &["-u", "+%Y-%m-%d-%H%M"]);
        let change = output(
            "jj",
            &[
                // Only this directory's repository. By default jj also looks in
                // the parents, which could find someone else's.
                "--repository=.",
                // A build shouldn't snapshot the working copy.
                "--ignore-working-copy",
                "--color=never",
                "log",
                "--no-graph",
                "--revisions=@",
                "--template=change_id.short()",
            ],
        );
        format!("{date}+{change}-dev")
    });
    println!("cargo::rustc-env=FRY_VERSION={version}");
    // Declaring any rerun-if replaces cargo's default of watching every package
    // file, so the sources need listing too.
    println!("cargo::rerun-if-env-changed=FRY_VERSION");
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=src");
}

/// What the command prints, or `unknown` if it's missing, fails, or prints
/// nothing. An archive has no jj repository, and CI and nix builds have no jj.
fn output(program: &str, args: &[&str]) -> String {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|stdout| stdout.trim().to_owned())
        .filter(|stdout| !stdout.is_empty())
        .unwrap_or_else(|| "unknown".to_owned())
}

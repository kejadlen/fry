mod cli;

use std::process::ExitCode;

use clap::Parser as _;
use tracing_subscriber::EnvFilter;

/// The exit status for every error. clap uses it for usage errors too.
const EXIT_ERROR: u8 = 2;

fn main() -> ExitCode {
    miette::set_panic_hook();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();

    // Exits by itself for --help (0) and usage errors (2).
    let cli = cli::Cli::parse();

    // `miette::Result` from `main` would exit 1, which means "no match".
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(report) => {
            eprintln!("{report:?}");
            ExitCode::from(EXIT_ERROR)
        }
    }
}

fn run(cli: cli::Cli) -> miette::Result<()> {
    let options = cli.into_options()?;
    tracing::debug!(?options, "parsed options");

    Err(miette::miette!("the picker isn't implemented yet"))
}

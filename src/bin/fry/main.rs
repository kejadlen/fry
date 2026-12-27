mod cli;

use std::io;
use std::io::Write as _;
use std::process::ExitCode;

use clap::Parser as _;
use fry::app;
use fry::app::Outcome;
use miette::IntoDiagnostic as _;
use miette::WrapErr as _;
use tracing_subscriber::EnvFilter;

// `docs/reference.md` lists the exit statuses.
const EXIT_NO_MATCH: u8 = 1;
/// The exit status for every error. clap uses it for usage errors too.
const EXIT_ERROR: u8 = 2;
const EXIT_ABORTED: u8 = 130;

fn main() -> ExitCode {
    miette::set_panic_hook();
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::from_default_env())
        .with_writer(io::stderr)
        .init();

    // Exits by itself for --help (0) and usage errors (2).
    let cli = cli::Cli::parse();

    // `miette::Result` from `main` would exit 1, which means "no match".
    run(cli).unwrap_or_else(|report| {
        eprintln!("{report:?}");
        ExitCode::from(EXIT_ERROR)
    })
}

#[tokio::main]
async fn run(cli: cli::Cli) -> miette::Result<ExitCode> {
    let options = cli.into_options()?;
    tracing::debug!(?options, "parsed options");

    Ok(match app::run(options).await? {
        Outcome::Accepted(output) => {
            write(&output)
                .into_diagnostic()
                .wrap_err("failed to write the accepted record")?;
            ExitCode::SUCCESS
        }
        Outcome::NoMatch => ExitCode::from(EXIT_NO_MATCH),
        Outcome::Aborted => ExitCode::from(EXIT_ABORTED),
    })
}

fn write(output: &[u8]) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(output)?;
    stdout.flush()
}

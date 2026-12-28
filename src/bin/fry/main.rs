mod cli;

use std::io;
use std::io::Write as _;
use std::panic;
use std::process::ExitCode;

use clap::Parser as _;
use fry::app;
use fry::app::Outcome;
use fry::frecency;
use miette::IntoDiagnostic as _;
use miette::WrapErr as _;
use tracing_subscriber::EnvFilter;

// `docs/reference.md` lists the exit statuses.
const EXIT_NO_MATCH: u8 = 1;
/// The exit status for every error, panics included. clap uses it for usage
/// errors too.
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

    // A panic unwinds to here, restoring the terminal and killing the preview
    // on the way. The panic hook has already printed it, and left to itself it
    // would exit 101.
    let result = panic::catch_unwind(|| run(cli));
    let Ok(result) = result else {
        return ExitCode::from(EXIT_ERROR);
    };

    // `miette::Result` from `main` would exit 1, which means "no match".
    result.unwrap_or_else(|report| {
        // Unlike `eprintln!`, this doesn't panic if stderr is gone.
        let _ = writeln!(io::stderr(), "{report:?}");
        ExitCode::from(EXIT_ERROR)
    })
}

#[tokio::main]
async fn run(cli: cli::Cli) -> miette::Result<ExitCode> {
    let options = cli.into_options()?;
    tracing::debug!(?options, "parsed options");

    let remember = options.frecency.is_some();

    Ok(match app::run(options).await? {
        Outcome::Accepted { output, values } => {
            write(&output)
                .into_diagnostic()
                .wrap_err("failed to write the accepted records")?;
            // The caller has its records, so failing to save is only a warning.
            if remember && let Err(error) = frecency::save(&values) {
                let report =
                    miette::Report::new(error).wrap_err("what you picked wasn't remembered");
                let _ = writeln!(io::stderr(), "{report:?}");
            }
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

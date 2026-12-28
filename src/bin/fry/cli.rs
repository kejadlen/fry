//! The command line, as `docs/reference.md` describes it.

use clap::Parser;
use clap::ValueEnum;
use fry::app::Options;
use fry::frecency::Scope;
use fry::search::Order;
use fry::ui::AcceptKeyError;
use fry::ui::parse_accept_keys;

/// Set by `build.rs`.
const VERSION: &str = env!("FRY_VERSION");

/// A fuzzy finder. Reads records from stdin, draws on /dev/tty, and writes the
/// accepted records to stdout.
#[derive(Debug, Parser)]
// A repeated option overrides the earlier one, so a shell alias's defaults can
// be overridden.
#[command(name = "fry", version = VERSION, args_override_self = true)]
pub struct Cli {
    /// Start with TEXT as the query
    #[arg(
        short,
        long,
        value_name = "TEXT",
        default_value = "",
        hide_default_value = true,
        allow_hyphen_values = true
    )]
    query: String,

    /// Records end in NUL instead of newline
    #[arg(short = '0', long)]
    read0: bool,

    /// Each record is value<TAB>label: match the label, output the value
    #[arg(short, long)]
    keyed: bool,

    /// Match the query as a substring instead of fuzzily
    #[arg(short, long)]
    exact: bool,

    /// Select any number of records with Tab and Shift-Tab, and accept them all
    #[arg(short, long)]
    multi: bool,

    /// How to order matches
    #[arg(long, value_enum, default_value_t = OrderArg::Rank)]
    order: OrderArg,

    /// Remember picks, and rank records higher the more often and recently they
    /// were picked, either in this directory (cwd) or anywhere (all)
    #[arg(long, value_name = "SCOPE", value_enum)]
    frecency: Option<ScopeArg>,

    /// Show TEXT on a line above the prompt
    #[arg(long, value_name = "TEXT", allow_hyphen_values = true)]
    header: Option<String>,

    /// Show the output of `sh -c CMD` for the highlighted record, with {} as
    /// its value
    #[arg(long, value_name = "CMD", allow_hyphen_values = true)]
    preview: Option<String>,

    /// Extra keys that accept, comma-separated, such as ctrl-y,ctrl-o
    #[arg(long, value_name = "KEYS")]
    accept: Option<String>,
}

impl Cli {
    /// `--accept` is parsed here rather than by clap, which would drop the
    /// error's help text.
    pub fn into_options(self) -> Result<Options, AcceptKeyError> {
        let accept = self
            .accept
            .as_deref()
            .map(|list| parse_accept_keys(list, self.multi))
            .transpose()?
            .unwrap_or_default();

        Ok(Options {
            query: self.query,
            read0: self.read0,
            keyed: self.keyed,
            exact: self.exact,
            multi: self.multi,
            order: match self.order {
                OrderArg::Rank => Order::Rank,
                OrderArg::Input => Order::Input,
            },
            frecency: self.frecency.map(|scope| match scope {
                ScopeArg::Cwd => Scope::Cwd,
                ScopeArg::All => Scope::All,
            }),
            header: self.header,
            preview: self.preview,
            accept,
        })
    }
}

/// [`Order`] as clap reads it, which keeps clap out of the library.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum OrderArg {
    Rank,
    Input,
}

/// [`Scope`] as clap reads it.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum ScopeArg {
    Cwd,
    All,
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use clap::error::ErrorKind;
    use fry::ui::AcceptKey;

    use super::*;

    fn options(args: &[&str]) -> Options {
        Cli::try_parse_from(["fry"].iter().chain(args))
            .unwrap()
            .into_options()
            .unwrap()
    }

    #[test]
    fn defaults() {
        assert_eq!(options(&[]), Options::default());
    }

    #[test]
    fn long_forms() {
        let parsed = options(&[
            "--query",
            "q",
            "--read0",
            "--keyed",
            "--exact",
            "--multi",
            "--order",
            "input",
            "--frecency",
            "cwd",
            "--header",
            "h",
            "--preview",
            "cat {}",
            "--accept",
            "ctrl-y,ctrl-o",
        ]);

        assert_eq!(
            parsed,
            Options {
                query: "q".into(),
                read0: true,
                keyed: true,
                exact: true,
                multi: true,
                order: Order::Input,
                frecency: Some(Scope::Cwd),
                header: Some("h".into()),
                preview: Some("cat {}".into()),
                accept: vec![AcceptKey::Ctrl('y'), AcceptKey::Ctrl('o')],
            }
        );
    }

    #[test]
    fn short_forms() {
        let expected = Options {
            query: "q".into(),
            read0: true,
            keyed: true,
            exact: true,
            multi: true,
            ..Options::default()
        };

        assert_eq!(options(&["-q", "q", "-0", "-k", "-e", "-m"]), expected);
        assert_eq!(options(&["-0kemqq"]), expected);
    }

    #[test]
    fn version() {
        for flag in ["--version", "-V"] {
            let printed = Cli::try_parse_from(["fry", flag]).unwrap_err();

            assert_eq!(printed.kind(), ErrorKind::DisplayVersion);
            assert_eq!(printed.exit_code(), 0);
            assert_eq!(printed.to_string(), format!("fry {VERSION}\n"));
        }
    }

    #[test]
    fn order_rank() {
        assert_eq!(options(&["--order=rank"]).order, Order::Rank);
    }

    #[test]
    fn frecency_all() {
        assert_eq!(options(&["--frecency=all"]).frecency, Some(Scope::All));
    }

    #[test]
    fn text_may_start_with_a_hyphen() {
        let parsed = options(&["-q", "-x", "--header", "--", "--preview", "-n {}"]);

        assert_eq!(parsed.query, "-x");
        assert_eq!(parsed.header.as_deref(), Some("--"));
        assert_eq!(parsed.preview.as_deref(), Some("-n {}"));
    }

    #[test]
    fn multi_keeps_tab_from_accepting() {
        let parse = |args: &[&str]| Cli::try_parse_from(args).unwrap().into_options();

        assert!(parse(&["fry", "--accept", "tab"]).is_ok());
        assert!(parse(&["fry", "--accept", "tab", "-m"]).is_err());
    }

    #[test]
    fn a_repeated_option_overrides_the_earlier_one() {
        let parsed = options(&[
            "-e",
            "-e",
            "-q",
            "a",
            "-q",
            "b",
            "--accept=tab",
            "--accept=f1",
        ]);

        assert!(parsed.exact);
        assert_eq!(parsed.query, "b");
        assert_eq!(parsed.accept, [AcceptKey::F(1)]);
    }
}

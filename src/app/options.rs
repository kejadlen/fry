//! What the command line asks of fry.

use crate::frecency::Scope;
use crate::search::Mode;
use crate::search::Order;
use crate::search::Search;
use crate::ui::AcceptKey;

/// What the command line asks of fry. `docs/reference.md` defines each field's
/// option.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    pub query: String,
    pub read0: bool,
    pub keyed: bool,
    pub exact: bool,
    pub multi: bool,
    pub order: Order,
    pub frecency: Option<Scope>,
    pub header: Option<String>,
    pub preview: Option<String>,
    /// Empty exactly when `--accept` wasn't given, which also decides whether
    /// the output names the accepting key. `enter` accepts whether or not it
    /// is listed here.
    pub accept: Vec<AcceptKey>,
}

impl Options {
    pub(crate) fn search(&self) -> Search {
        Search {
            mode: if self.exact { Mode::Exact } else { Mode::Fuzzy },
            order: self.order,
        }
    }
}

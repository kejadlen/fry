//! The event loop, and the only owner of state.

use crate::search::Order;
use crate::ui::AcceptKey;

/// What the command line asks of fry. `docs/reference.md` defines each field's
/// option.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Options {
    pub query: String,
    pub read0: bool,
    pub keyed: bool,
    pub exact: bool,
    pub order: Order,
    pub header: Option<String>,
    pub preview: Option<String>,
    /// Empty exactly when `--accept` wasn't given, which also decides whether
    /// the output names the accepting key. `enter` accepts whether or not it
    /// is listed here.
    pub accept: Vec<AcceptKey>,
}

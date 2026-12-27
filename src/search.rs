//! Turning a query, a matching mode, an order, and candidates into ordered hits.

/// How matches are ordered (`--order`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Order {
    /// Highest score first.
    #[default]
    Rank,
    /// The order records arrived in.
    Input,
}

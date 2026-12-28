//! fry, a fuzzy finder. `docs/architecture.md` describes the modules.

#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing,
        clippy::arithmetic_side_effects
    )
)]

pub mod ansi;
pub mod app;
pub mod candidate;
pub mod frecency;
pub mod matcher;
mod parallel;
pub mod preview;
pub mod reader;
pub mod search;
pub mod ui;

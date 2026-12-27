//! The event loop, and the only owner of state.
//!
//! [`run`] does all the IO. The state it drives is a `Picker`, which takes in
//! events as values and hands back what to do about them.

mod candidates;
mod options;
mod picker;
mod run;

pub use options::Options;
pub use picker::Outcome;
pub use run::RunError;
pub use run::run;

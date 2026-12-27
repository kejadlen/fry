//! Running the preview command for the highlighted record.

mod process;
mod worker;

pub use worker::Event;
pub use worker::Output;
pub use worker::Preview;
pub use worker::StartError;

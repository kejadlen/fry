//! Drawing on `/dev/tty` and mapping keys to actions.

mod key;

pub use key::AcceptKey;
pub use key::AcceptKeyError;
pub use key::parse_accept_keys;

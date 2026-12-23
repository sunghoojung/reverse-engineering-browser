//! WebSocket connections and their messages, as protocol/native-websocket-v1.md
//! records them.
pub(crate) mod document;
mod log;
mod positions;
pub(crate) mod read;
pub(crate) mod records;
pub(crate) mod scan;
mod sizes;
pub(crate) mod store;
#[cfg(test)]
pub(crate) mod tests;
pub(crate) mod text;

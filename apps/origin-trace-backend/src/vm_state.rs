//! What a guest VM held at every step of a replay, and what each of its values is
//! for: its position in the program, its registers, its stack, its memory.
//!
//! `reb-replay` follows a dispatcher and writes `states.bin`
//! (protocol/vm-states-v1.md). [`machine`] makes any step of it readable at once.
mod column;
pub mod file;
pub mod finder;
pub mod finder_wasm;
pub mod machine;
pub mod meaning;
pub mod listing;
pub mod model;
pub mod picture;
pub mod rows;
pub mod trace;
pub mod view;
pub mod value;

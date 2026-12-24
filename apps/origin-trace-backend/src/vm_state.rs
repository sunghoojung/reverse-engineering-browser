//! What a guest VM held at every step of a replay, and what each of its values is
//! for: its position in the program, its registers, its stack, its memory.
//!
//! `reb-replay` follows a dispatcher and writes `states.bin`
//! (protocol/vm-states-v1.md). [`machine`] makes any step of it readable at once.
mod column;
#[cfg(test)]
#[path = "../tests/support/vm_doubts.rs"]
mod doubts;
pub mod file;
pub mod finder;
pub mod finder_wasm;
mod frames;
#[cfg(test)]
#[path = "../tests/support/vm_states.rs"]
pub mod guests;
#[cfg(test)]
#[path = "../tests/support/vm_known.rs"]
pub(crate) mod known;
pub mod listing;
pub mod machine;
pub mod meaning;
pub mod model;
pub mod picture;
pub mod rows;
#[cfg(test)]
#[path = "../tests/support/vm_shapes.rs"]
pub(crate) mod shapes;
#[cfg(test)]
#[path = "../tests/support/vm_shapes_wasm.rs"]
mod shapes_wasm;
pub mod silent;
mod spread;
#[cfg(test)]
mod tests;
pub mod trace;
pub mod value;
pub mod view;

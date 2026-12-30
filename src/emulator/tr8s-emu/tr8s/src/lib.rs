//! Runs the TR-8S's own firmware: both processor cores and the sound DSPs, with models of the chips
//! around them.

pub mod bus;
pub mod card;
pub mod cpu;
pub mod decode;
pub mod dsp;
pub mod empty;
pub mod firmware;
mod exec;
pub mod io;
pub mod machine;
pub mod front;
pub mod memory;
pub mod stand_ins;

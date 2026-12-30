//! Runs the TR-8S's own firmware: both processor cores and the sound DSPs, with models of the chips
//! around them.

pub mod card;
pub mod decode;
pub mod dsp;
pub mod io;
pub mod front;
pub mod stand_ins;

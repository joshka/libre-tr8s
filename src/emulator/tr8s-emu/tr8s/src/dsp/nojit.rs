//! Stands in for `jit.rs` where there is no translator: everything runs in the interpreter.

use super::decode::Insn;
use super::exec::{Core, Shared};

pub const CALL: u32 = 1;
pub const RETURN: u32 = 2;
pub const HALT: u32 = 3;

pub enum Block {}

pub struct Jit {
    pub blocks: Vec<Option<Box<Block>>>,
}

impl Jit {
    pub fn new() -> Option<Jit> {
        None
    }

    pub fn changed(&mut self, _: usize) {}

    pub fn set_live(&mut self, _: bool) {}

    /// # Safety
    /// Never runs.
    pub unsafe fn run(&self, _: usize, _: *mut Core, _: *mut Shared) -> u32 {
        unreachable!()
    }

    pub fn compile(&mut self, _: usize, _: usize, _: impl FnMut(usize) -> Box<Insn>) -> bool {
        false
    }
}

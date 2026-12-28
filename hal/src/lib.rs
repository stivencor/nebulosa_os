//! Hardware abstraction layer traits and contracts for Nebulosa OS.
//!
//! `boot` defines the arch-agnostic boot handoff (NBL-4). The agnostic
//! traits (memory, interrupts, timer, framebuffer, block) land with their
//! first real consumers in Fases 3–5 (see `project/ARCHITECTURE.md`).
//! Host tests run with std; the crate is no_std otherwise.

#![cfg_attr(not(test), no_std)]

pub mod boot;
pub mod console;
pub mod frame;
pub mod gfx;
pub mod heap;
pub mod input;
pub mod ipc;
pub mod time;

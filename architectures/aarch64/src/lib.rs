//! AArch64 architecture support for Nebulosa OS (NBL-17).
//!
//! Per ADR-0003, all system-register access lives here. The spike console
//! is semihosting (HHDM maps only RAM until paging, Fase 5+); the EL1
//! vector table lands with basic sync/IRQ handling.

#![no_std]

pub mod console;
pub mod exceptions;
pub mod paging;

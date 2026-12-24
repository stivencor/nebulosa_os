//! Tick source trait (NBL-37): arch-agnostic time counting for code that
//! must not know whether the ticks come from a PIT, LAPIC timer or the
//! AArch64 virtual timer.

pub trait TickSource {
    fn ticks(&self) -> u64;
}

//! Nebulosa OS kernel entry point (Fase 1 skeleton).
//!
//! Only proves the `no_std` binary type-checks for `x86_64-unknown-none`
//! and `aarch64-unknown-none`. Boot handoff (BootInfo) arrives in Fase 2/3.

#![no_std]
#![no_main]

use core::panic::PanicInfo;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    loop {
        core::hint::spin_loop();
    }
}

/// Kernel entry symbol expected by bare-metal targets.
///
/// # Safety
/// Called by the bootloader/firmware handoff with a valid stack; this
/// skeleton performs no memory access before halting.
#[no_mangle]
pub extern "C" fn _start() -> ! {
    loop {
        core::hint::spin_loop();
    }
}

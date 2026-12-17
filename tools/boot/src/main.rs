//! NBL-9 boot harness: builds a UEFI disk image from the kernel ELF, runs it
//! in QEMU with OVMF and asserts the kernel's serial banner.
//!
//! Usage (from the workspace root):
//!   cargo build -p nebulosa-kernel --target x86_64-unknown-none
//!   cargo run -p boot -- target/x86_64-unknown-none/debug/nebulosa-kernel

use std::env;
use std::path::PathBuf;
use std::process::Command;

const BANNER: &str = "Nebulosa OS x86_64 boot OK";

fn main() {
    let kernel_elf = PathBuf::from(
        env::args()
            .nth(1)
            .expect("usage: boot <path-to-kernel-elf>"),
    );

    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let fw_dir = workspace.join("build/firmware/edk2-stable202611-r1-bin/x64");
    let img = workspace.join("target/boot/uefi.img");
    let serial_log = workspace.join("target/boot/serial.log");
    let qemu = env::var("QEMU_X86_64")
        .unwrap_or_else(|_| r"C:\Program Files\QEMU\qemu-system-x86_64.exe".into());

    std::fs::create_dir_all(img.parent().expect("img has parent dir"))
        .expect("failed to create boot output dir");

    bootloader::UefiBoot::new(&kernel_elf)
        .create_disk_image(&img)
        .expect("failed to create UEFI disk image");

    let _ = std::fs::remove_file(&serial_log);

    let status = Command::new(&qemu)
        .arg("-drive")
        .arg(format!("format=raw,file={}", img.display()))
        .arg("-drive")
        .arg(format!(
            "if=pflash,format=raw,unit=0,file={},readonly=on",
            fw_dir.join("code.fd").display()
        ))
        .arg("-drive")
        .arg(format!(
            "if=pflash,format=raw,unit=1,file={},snapshot=on",
            fw_dir.join("vars.fd").display()
        ))
        .arg("-serial")
        .arg(format!("file:{}", serial_log.display()))
        .arg("-display")
        .arg("none")
        .arg("-device")
        .arg("isa-debug-exit,iobase=0xf4,iosize=0x04")
        .status()
        .expect("failed to run qemu-system-x86_64");

    let log = std::fs::read_to_string(&serial_log).unwrap_or_default();
    let banner_ok = log.contains(BANNER);
    // isa-debug-exit value 0x10: Linux QEMU exits 16, Windows QEMU exits 33
    // (both observed; treat either as the kernel's deterministic success).
    let exit_ok = matches!(status.code(), Some(0x10) | Some(0x21));

    println!("--- serial log ---\n{log}------------------");
    match (exit_ok, banner_ok) {
        (true, true) => println!("BOOT SPIKE OK ({})", img.display()),
        (true, false) => {
            eprintln!("FAIL: QEMU exited successfully but the banner is missing");
            std::process::exit(1);
        }
        (false, _) => {
            eprintln!("FAIL: unexpected QEMU exit status {status:?}");
            std::process::exit(1);
        }
    }
}

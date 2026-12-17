//! NBL-9 Limine spike harness: builds a hybrid ISO with the Limine
//! bootloader (via Docker/xorriso), installs the BIOS stages and boots it in
//! QEMU with OVMF, asserting the kernel's serial banner.
//!
//! Build the kernel for this path first (from the workspace root):
//!   cargo build --no-default-features --features boot-limine -p nebulosa-kernel --target x86_64-unknown-none --config "target.x86_64-unknown-none.rustflags=['-C','code-model=kernel','-C','relocation-model=static','-C','link-arg=-Tkernel/linker.ld']"
//!   cargo run -p boot --bin mkiso -- target/x86_64-unknown-none/debug/nebulosa-kernel

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const BANNER: &str = "Nebulosa OS x86_64 boot OK";

fn copy(src: &Path, dst: &Path) {
    fs::copy(src, dst)
        .unwrap_or_else(|e| panic!("copy {} -> {}: {e}", src.display(), dst.display()));
}

fn main() {
    let kernel_elf = PathBuf::from(
        env::args()
            .nth(1)
            .expect("usage: mkiso <path-to-kernel-elf>"),
    );

    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let limine_bin = workspace.join("build/firmware/limine/limine-binary");
    let iso_root = workspace.join("target/limine/iso-root");
    let iso = workspace.join("target/limine/nebulosa.iso");
    let serial_log = workspace.join("target/limine/serial.log");
    let qemu = env::var("QEMU_X86_64")
        .unwrap_or_else(|_| r"C:\Program Files\QEMU\qemu-system-x86_64.exe".into());

    // 1. Assemble the ISO root (Limine stages + config + kernel).
    fs::create_dir_all(iso_root.join("boot")).expect("create boot dir");
    fs::create_dir_all(iso_root.join("EFI/BOOT")).expect("create EFI dir");
    copy(
        &limine_bin.join("limine-bios-cd.bin"),
        &iso_root.join("limine-bios-cd.bin"),
    );
    copy(
        &limine_bin.join("limine-uefi-cd.bin"),
        &iso_root.join("limine-uefi-cd.bin"),
    );
    copy(
        &limine_bin.join("BOOTX64.EFI"),
        &iso_root.join("EFI/BOOT/BOOTX64.EFI"),
    );
    copy(&kernel_elf, &iso_root.join("boot/nebulosa-kernel"));
    fs::write(
        iso_root.join("limine.conf"),
        "timeout: 0\n\n/Nebulosa OS\n    protocol: limine\n    path: boot():/boot/nebulosa-kernel\n",
    )
    .expect("write limine.conf");

    // 2. Build the hybrid ISO (xorriso inside Docker; Linux matches CI).
    // canonicalize() yields a \\?\C:\ extended-length path that Docker rejects.
    let ws_win = workspace
        .canonicalize()
        .expect("canonical workspace")
        .to_str()
        .expect("workspace is valid UTF-8")
        .trim_start_matches(r"\\?\")
        .to_string();
    let iso_name = iso.file_name().unwrap().to_str().unwrap();
    let root_name = "target/limine/iso-root";
    let xorriso_cmd = format!(
        "apk add -q xorriso && xorriso -as mkisofs -R -r -J -b limine-bios-cd.bin \
         -no-emul-boot -boot-load-size 4 -boot-info-table -hfsplus -apm-block-size 2048 \
         --efi-boot limine-uefi-cd.bin -efi-boot-part --efi-boot-image --protective-msdos-label \
         {root_name}/ -o target/limine/{iso_name}"
    );
    let build_status = Command::new("docker")
        .arg("run")
        .arg("--rm")
        .arg("-v")
        .arg(format!("{ws_win}:/work"))
        .arg("-w")
        .arg("/work")
        .arg("alpine:3.20")
        .arg("sh")
        .arg("-c")
        .arg(&xorriso_cmd)
        .status()
        .expect("failed to run docker (xorriso)");
    assert!(build_status.success(), "xorriso ISO build failed");

    // 3. Install Limine BIOS stages into the ISO (enables legacy boot too).
    let limine_tool = limine_bin.join("limine-tool-windows-x86/limine.exe");
    let install_status = Command::new(&limine_tool)
        .arg("bios-install")
        .arg(&iso)
        .status()
        .expect("failed to run limine.exe");
    assert!(install_status.success(), "limine bios-install failed");

    // 4. Boot the ISO in QEMU (UEFI) and assert the serial banner.
    let _ = fs::remove_file(&serial_log);
    let status = Command::new(&qemu)
        .arg("-m")
        .arg("256")
        .arg("-cdrom")
        .arg(&iso)
        .arg("-drive")
        .arg(format!(
            "if=pflash,format=raw,unit=0,file={},readonly=on",
            workspace
                .join("build/firmware/edk2-stable202611-r1-bin/x64/code.fd")
                .display()
        ))
        .arg("-drive")
        .arg(format!(
            "if=pflash,format=raw,unit=1,file={},snapshot=on",
            workspace
                .join("build/firmware/edk2-stable202611-r1-bin/x64/vars.fd")
                .display()
        ))
        .arg("-serial")
        .arg(format!("file:{}", serial_log.display()))
        .arg("-display")
        .arg("none")
        .arg("-device")
        .arg("isa-debug-exit,iobase=0xf4,iosize=0x04")
        .status()
        .expect("failed to run qemu-system-x86_64");

    let log = fs::read_to_string(&serial_log).unwrap_or_default();
    let banner_ok = log.contains(BANNER);
    // isa-debug-exit value 0x10: Linux QEMU exits 16, Windows QEMU exits 33.
    let exit_ok = matches!(status.code(), Some(0x10) | Some(0x21));

    println!("--- serial log ---\n{log}------------------");
    match (exit_ok, banner_ok) {
        (true, true) => println!("LIMINE SPIKE OK ({})", iso.display()),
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

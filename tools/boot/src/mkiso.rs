//! Boot spike harness (NBL-9/NBL-7): builds a hybrid ISO with the Limine
//! bootloader (via Docker/xorriso), installs the BIOS stages, boots it in
//! QEMU and asserts the kernel's serial banner via log polling.
//!
//! Usage (from the workspace root):
//!   mkiso x86_64  target/x86_64-unknown-none/debug/nebulosa-kernel
//!   mkiso aarch64 target/aarch64-unknown-none/debug/nebulosa-kernel

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::thread;
use std::time::{Duration, Instant};

/// Terminal marker of the ordered init sequence (NBL-12).
const BANNER: &str = "[ready]";
const LOG_TIMEOUT: Duration = Duration::from_secs(120);

fn copy(src: &Path, dst: &Path) {
    fs::copy(src, dst)
        .unwrap_or_else(|e| panic!("copy {} -> {}: {e}", src.display(), dst.display()));
}

fn main() {
    let mut args = env::args().skip(1);
    let arch = args
        .next()
        .expect("usage: mkiso <x86_64|aarch64> <kernel-elf>");
    let kernel_elf = PathBuf::from(args.next().expect("usage: mkiso <arch> <kernel-elf>"));
    assert!(
        arch == "x86_64" || arch == "aarch64",
        "arch must be x86_64 or aarch64"
    );

    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let limine_bin = workspace.join("build/firmware/limine/limine-binary");
    let iso_root = workspace.join("target/limine/iso-root");
    let iso = workspace.join(format!("target/limine/nebulosa-{arch}.iso"));
    let serial_log = workspace.join(format!("target/limine/serial-{arch}.log"));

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
    let efi_name = if arch == "x86_64" {
        "BOOTX64.EFI"
    } else {
        "BOOTAA64.EFI"
    };
    copy(
        &limine_bin.join(efi_name),
        &iso_root.join("EFI/BOOT").join(efi_name),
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
    let xorriso_cmd = format!(
        "apk add -q xorriso && xorriso -as mkisofs -R -r -J -b limine-bios-cd.bin \
         -no-emul-boot -boot-load-size 4 -boot-info-table -hfsplus -apm-block-size 2048 \
         --efi-boot limine-uefi-cd.bin -efi-boot-part --efi-boot-image --protective-msdos-label \
         target/limine/iso-root/ -o target/limine/{iso_name}"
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

    // 4. Boot the ISO in QEMU and poll the logs for the banner. Stale logs
    // from previous runs must go first (the banner check reads files).
    let console_log = workspace.join("target/limine/semihosting.log");
    let _ = fs::remove_file(&serial_log);
    let _ = fs::remove_file(&console_log);
    let fw_dir = workspace.join("build/firmware/edk2-stable202611-r1-bin");
    let (qemu, mut cmd) = if arch == "x86_64" {
        let qemu = env::var("QEMU_X86_64")
            .unwrap_or_else(|_| r"C:\Program Files\QEMU\qemu-system-x86_64.exe".into());
        let mut cmd = Command::new(&qemu);
        cmd.arg("-m")
            .arg("256")
            .arg("-drive")
            .arg(format!("format=raw,file={}", iso.display()))
            .arg("-drive")
            .arg(format!(
                "if=pflash,format=raw,unit=0,file={},readonly=on",
                fw_dir.join("x64/code.fd").display()
            ))
            .arg("-drive")
            .arg(format!(
                "if=pflash,format=raw,unit=1,file={},snapshot=on",
                fw_dir.join("x64/vars.fd").display()
            ))
            .arg("-device")
            .arg("isa-debug-exit,iobase=0xf4,iosize=0x04");
        (qemu, cmd)
    } else {
        let qemu = env::var("QEMU_AARCH64")
            .unwrap_or_else(|_| r"C:\Program Files\QEMU\qemu-system-aarch64.exe".into());
        let mut cmd = Command::new(&qemu);
        cmd.arg("-M")
            .arg("virt")
            .arg("-cpu")
            .arg("cortex-a57")
            .arg("-m")
            .arg("256")
            .arg("-drive")
            .arg(format!("format=raw,file={}", iso.display()))
            .arg("-drive")
            .arg(format!(
                "if=pflash,format=raw,unit=0,file={},readonly=on",
                fw_dir.join("aarch64/code.fd").display()
            ))
            .arg("-drive")
            .arg(format!(
                "if=pflash,format=raw,unit=1,file={},snapshot=on",
                fw_dir.join("aarch64/vars.fd").display()
            ))
            // The aarch64 spike console uses semihosting (HHDM maps only RAM).
            // Route it to a file chardev: target=native writes straight to
            // the console, which a redirected pipe does not capture.
            .arg("-chardev")
            .arg(format!(
                "file,id=semihosting,path={}",
                workspace.join("target/limine/semihosting.log").display()
            ))
            .arg("-semihosting-config")
            .arg("enable=on,chardev=semihosting");
        (qemu, cmd)
    };
    cmd.arg("-serial")
        .arg(format!("file:{}", serial_log.display()))
        .arg("-display")
        .arg("none");

    // The aarch64 spike console goes through semihosting → chardev file.
    let mut child: Child = cmd
        .spawn()
        .unwrap_or_else(|e| panic!("failed to start {qemu}: {e}"));

    let started = Instant::now();
    let mut banner_ok = false;
    let mut exited: Option<std::process::ExitStatus> = None;
    while started.elapsed() < LOG_TIMEOUT {
        for log_path in [&serial_log, &console_log] {
            if let Ok(log) = fs::read_to_string(log_path) {
                if log.contains(BANNER) {
                    banner_ok = true;
                    break;
                }
            }
        }
        if banner_ok {
            break;
        }
        if let Some(status) = child.try_wait().expect("poll qemu") {
            exited = Some(status);
            for log_path in [&serial_log, &console_log] {
                if let Ok(log) = fs::read_to_string(log_path) {
                    if log.contains(BANNER) {
                        banner_ok = true;
                    }
                }
            }
            break;
        }
        thread::sleep(Duration::from_millis(500));
    }
    if child.try_wait().expect("poll qemu").is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }

    let log = fs::read_to_string(&serial_log).unwrap_or_default();
    let out = fs::read_to_string(&console_log).unwrap_or_default();
    println!("--- serial log ---\n{log}------------------");
    println!("--- semihosting console ---\n{out}------------------");
    match (banner_ok, exited) {
        (true, _) => println!("LIMINE {arch} SPIKE OK ({})", iso.display()),
        (false, Some(status)) => {
            eprintln!("FAIL: QEMU exited with {status:?} before the banner appeared");
            std::process::exit(1);
        }
        (false, None) => {
            eprintln!("FAIL: timeout ({LOG_TIMEOUT:?}) waiting for the banner");
            std::process::exit(1);
        }
    }
}

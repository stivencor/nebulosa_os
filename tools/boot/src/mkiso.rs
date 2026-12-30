//! Boot spike harness (NBL-9/NBL-7/NBL-11): builds a hybrid ISO with the
//! Limine bootloader (native xorriso, Docker fallback), optionally installs
//! the BIOS stages, boots it in QEMU and asserts the kernel's init sequence
//! via log polling.
//!
//! Usage (from the workspace root):
//!   mkiso x86_64  target/x86_64-unknown-none/debug/nebulosa-kernel
//!   mkiso aarch64 target/aarch64-unknown-none/debug/nebulosa-kernel

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// Terminal marker of the ordered init sequence (NBL-12).
const BANNER: &str = "[ready]";
const LOG_TIMEOUT: Duration = Duration::from_secs(120);

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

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
    // Stage 3: loaded from the boot filesystem by stage 2; without it Limine
    // panics with "Stage 3 file not found" (root, /boot, /limine, /boot/limine).
    copy(
        &limine_bin.join("limine-bios.sys"),
        &iso_root.join("limine-bios.sys"),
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

    // 2. Build the hybrid ISO. Native xorriso when available (CI/Linux);
    // Docker fallback for hosts without it (Windows dev box).
    let iso_name = iso.file_name().unwrap().to_str().unwrap();
    let xorriso_args = [
        "-as",
        "mkisofs",
        "-R",
        "-r",
        "-J",
        "-b",
        "limine-bios-cd.bin",
        "-no-emul-boot",
        "-boot-load-size",
        "4",
        "-boot-info-table",
        "-hfsplus",
        "-apm-block-size",
        "2048",
        "--efi-boot",
        "limine-uefi-cd.bin",
        "-efi-boot-part",
        "--efi-boot-image",
        "--protective-msdos-label",
        "target/limine/iso-root/",
        "-o",
        &format!("target/limine/{iso_name}"),
    ];
    let native_xorriso = Command::new("xorriso")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok();
    let build_status = if native_xorriso {
        Command::new("xorriso")
            .args(xorriso_args)
            .current_dir(&workspace)
            .status()
            .expect("failed to run xorriso")
    } else {
        // canonicalize() yields a \\?\C:\ extended-length path Docker rejects.
        let ws_win = workspace
            .canonicalize()
            .expect("canonical workspace")
            .to_str()
            .expect("workspace is valid UTF-8")
            .trim_start_matches(r"\\?\")
            .to_string();
        let script = format!(
            "apk add -q xorriso && xorriso {}",
            xorriso_args
                .iter()
                .map(|a| shell_quote(a))
                .collect::<Vec<_>>()
                .join(" ")
        );
        Command::new("docker")
            .arg("run")
            .arg("--rm")
            .arg("-v")
            .arg(format!("{ws_win}:/work"))
            .arg("-w")
            .arg("/work")
            .arg("alpine:3.20")
            .arg("sh")
            .arg("-c")
            .arg(&script)
            .status()
            .expect("failed to run docker (xorriso)")
    };
    assert!(build_status.success(), "xorriso ISO build failed");

    // 3. Install Limine BIOS stages (legacy boot). Best-effort: the UEFI
    // smoke does not depend on it, and the Linux binary bundle ships no
    // host tool (limine.c must be compiled there).
    let limine_tool = if cfg!(windows) {
        limine_bin.join("limine-tool-windows-x86/limine.exe")
    } else {
        limine_bin.join("limine")
    };
    if let Ok(install_status) = Command::new(&limine_tool)
        .arg("bios-install")
        .arg(&iso)
        .status()
    {
        if !install_status.success() {
            eprintln!("WARN: limine bios-install failed (UEFI smoke unaffected)");
        }
    } else {
        eprintln!("WARN: limine host tool not available (UEFI smoke unaffected)");
    }

    // 4. Boot the ISO in QEMU and poll the logs for the banner. Stale logs
    // from previous runs must go first (the banner check reads files).
    let console_log = workspace.join("target/limine/semihosting.log");
    let _ = fs::remove_file(&serial_log);
    let _ = fs::remove_file(&console_log);
    let fw_dir = workspace.join("build/firmware/edk2-stable202611-r1-bin");
    let (qemu, mut cmd) = if arch == "x86_64" {
        let default = if cfg!(windows) {
            r"C:\Program Files\QEMU\qemu-system-x86_64.exe"
        } else {
            "qemu-system-x86_64"
        };
        let qemu = env::var("QEMU_X86_64").unwrap_or_else(|_| default.into());
        let mut cmd = Command::new(&qemu);
        // NBL-38/NBL-41: the boot ISO goes explicitly to AHCI port 0 as an
        // ATAPI CD-ROM, and a minimal FAT32 test image (with HELLO.TXT) to
        // AHCI port 1 as a plain ATA disk for the storage + filesystem smokes.
        let disk_path = workspace.join("target/limine/disk0.img");
        let mut img = vec![0u8; 1024 * 1024];
        // BPB (sector 0) matching the nebulosa-fs parser expectations.
        img[510] = 0x55;
        img[511] = 0xAA;
        img[11..13].copy_from_slice(&[0x00, 0x02]); // bytes/sector = 512
        img[13] = 0x01; // secs/cluster = 1
        img[14..16].copy_from_slice(&[0x20, 0x00]); // reserved = 32
        img[16] = 0x02; // nfats = 2
        img[17..19].copy_from_slice(&[0x00, 0x00]); // root entries = 0
        img[19..21].copy_from_slice(&[0x00, 0x00]); // total16 = 0
        img[21] = 0xF8; // media
        img[22..24].copy_from_slice(&[0x00, 0x00]); // fat16 size = 0
        img[32..36].copy_from_slice(&[0x00, 0x08, 0x00, 0x00]); // total32 = 2048
        img[36..40].copy_from_slice(&[0x04, 0x00, 0x00, 0x00]); // fat32 size = 4
        img[44..48].copy_from_slice(&[0x02, 0x00, 0x00, 0x00]); // root cluster = 2
                                                                // FATs at sectors 32 and 36: clusters 2 and 3 = EOC.
        for fat_lba in [32u32, 36u32] {
            let base = fat_lba as usize * 512;
            img[base + 8..base + 12].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0x0F]);
            img[base + 12..base + 16].copy_from_slice(&[0xFF, 0xFF, 0xFF, 0x0F]);
        }
        // Root dir (cluster 2 = sector 40): one 8.3 entry HELLO.TXT.
        let root = 40 * 512;
        img[root..root + 11].copy_from_slice(b"HELLO   TXT");
        img[root + 11] = 0x20; // attr: archive
        img[root + 20..root + 22].copy_from_slice(&[0x00, 0x00]); // cluster hi
        img[root + 26..root + 28].copy_from_slice(&[0x03, 0x00]); // cluster lo = 3
        img[root + 28..root + 32].copy_from_slice(&[0x09, 0x00, 0x00, 0x00]); // size = 9
                                                                              // Data (cluster 3 = sector 41): "NBL-FAT32".
        let data = 41 * 512;
        img[data..data + 9].copy_from_slice(b"NBL-FAT32");
        fs::write(&disk_path, &img).expect("write disk0.img");
        cmd.arg("-m")
            .arg("256")
            // NBL-48: the default qemu64 model lacks SMEP/SMAP; -cpu max
            // exposes them so the CR4 write in userland::init doesn't fault.
            .arg("-cpu")
            .arg("max")
            .arg("-device")
            .arg("ich9-ahci,id=ahci")
            .arg("-drive")
            .arg(format!("format=raw,if=none,id=cd0,file={}", iso.display()))
            .arg("-device")
            .arg("ide-cd,drive=cd0,bus=ahci.0")
            .arg("-drive")
            .arg(format!(
                "format=raw,if=none,id=dk0,file={}",
                disk_path.display()
            ))
            .arg("-device")
            .arg("ide-hd,drive=dk0,bus=ahci.1")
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
        let default = if cfg!(windows) {
            r"C:\Program Files\QEMU\qemu-system-aarch64.exe"
        } else {
            "qemu-system-aarch64"
        };
        let qemu = env::var("QEMU_AARCH64").unwrap_or_else(|_| default.into());
        let mut cmd = Command::new(&qemu);
        cmd.arg("-M")
            .arg("virt,gic-version=3")
            // NBL-34: a ramfb display device so Limine can initialize a
            // framebuffer on virt (no display device otherwise).
            .arg("-device")
            .arg("ramfb")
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

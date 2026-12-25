//! AHCI storage, read-only (NBL-38): PCI enumeration over ports 0xCF8/0xCFC,
//! HBA BAR5 mapped MMIO, and a polled command engine issuing READ DMA EXT.
//!
//! Spike scope: single AHCI controller, one command slot, one data frame per
//! read, no interrupts (GHC.IE=0 — the handler-less polled path), no ATAPI
//! packet commands (the boot ISO is an ATAPI CD on ahci.0 and is skipped via
//! the PxSIG signature; the test disk is plain ATA on ahci.1).
//!
//! Layering: every register access lives here (arch-only rule); the kernel
//! consumes `init` + `read_lba` and verifies the harness's magic.

use crate::paging;
use crate::serial;
use core::fmt::Write;
use hal::frame::PhysicalFrameAllocator;
use x86_64::instructions::port::Port;

const PCI_ADDR: u16 = 0xCF8;
const PCI_DATA: u16 = 0xCFC;

const HBA_MMIO_VA: u64 = 0xFFFF_FFFF_9300_0000;

// HBA register offsets (BAR5).
const REG_GHC: u64 = 0x04; // bit0 HR, bit1 AE, bit31 IE
const REG_PI: u64 = 0x0C; // ports implemented bitmap
const PORTS_BASE: u64 = 0x100; // per-port registers, 0x80 stride

// Per-port register offsets.
const REG_PCLB: u64 = 0x00; // command list base (1 KiB aligned)
const REG_PFB: u64 = 0x08; // FIS receive base (256-aligned)
const REG_PCMD: u64 = 0x18; // bit0 ST, bit4 FRE, bit14 FR, bit15 CR
const REG_PTFD: u64 = 0x20; // bit0 ERR, bit3 DRQ, bit7 BSY
const REG_PSSTS: u64 = 0x28; // DET = bits 3:0
const REG_PSCTL: u64 = 0x2C; // DET = bits 3:0 (1 = COMRESET, 0 = off)
const REG_PSERR: u64 = 0x30; // write 1s to clear
const REG_PCI_CMD: u64 = 0x38; // command issued bitmap

static mut HBA_VA: u64 = 0;
static mut ATA_PORT: u32 = 0xFFFF_FFFF;

fn hba_rd(offset: u64) -> u32 {
    // SAFETY: the HBA window was mapped by init.
    unsafe {
        let va = core::ptr::addr_of!(HBA_VA).read_volatile();
        ((va + offset) as *const u32).read_volatile()
    }
}

fn hba_wr(offset: u64, v: u32) {
    // SAFETY: see hba_rd.
    unsafe {
        let va = core::ptr::addr_of!(HBA_VA).read_volatile();
        ((va + offset) as *mut u32).write_volatile(v);
    }
}

fn port_rd(port: u32, offset: u64) -> u32 {
    hba_rd(PORTS_BASE + port as u64 * 0x80 + offset)
}

fn port_wr(port: u32, offset: u64, v: u32) {
    hba_wr(PORTS_BASE + port as u64 * 0x80 + offset, v);
}

fn pci_read(bus: u8, dev: u8, fun: u8, offset: u8) -> u32 {
    // SAFETY: PCI config access over 0xCF8/0xCFC; the address is fully
    // composed (enable bit + bus/dev/fn/offset).
    unsafe {
        let mut a: Port<u32> = Port::new(PCI_ADDR);
        let mut d: Port<u32> = Port::new(PCI_DATA);
        let addr = 0x8000_0000u32
            | ((bus as u32) << 16)
            | ((dev as u32) << 11)
            | ((fun as u32) << 8)
            | ((offset as u32) & 0xFC);
        a.write(addr);
        d.read()
    }
}

fn pci_write(bus: u8, dev: u8, fun: u8, offset: u8, v: u32) {
    // SAFETY: see pci_read.
    unsafe {
        let mut a: Port<u32> = Port::new(PCI_ADDR);
        let mut d: Port<u32> = Port::new(PCI_DATA);
        let addr = 0x8000_0000u32
            | ((bus as u32) << 16)
            | ((dev as u32) << 11)
            | ((fun as u32) << 8)
            | ((offset as u32) & 0xFC);
        a.write(addr);
        d.write(v);
    }
}

/// Scans the PCI bus for the first AHCI controller (class 0106h), enables
/// memory + bus master, maps BAR5 and returns its physical address.
fn find_ahci() -> Option<(u64, u8, u8, u8)> {
    for bus in 0..2u8 {
        for dev in 0..32u8 {
            let vendor = pci_read(bus, dev, 0, 0x00) & 0xFFFF;
            if vendor == 0xFFFF {
                continue;
            }
            let class = (pci_read(bus, dev, 0, 0x08) >> 16) & 0xFFFF;
            if class != 0x0106 {
                continue;
            }
            // Command register: memory space + bus master.
            let cmd = pci_read(bus, dev, 0, 0x04);
            pci_write(bus, dev, 0, 0x04, cmd | 0x6);
            let bar5 = pci_read(bus, dev, 0, 0x24) & 0xFFFF_FFF0;
            return Some((bar5 as u64, bus, dev, 0));
        }
    }
    None
}

/// Spin-bounded wait; false on timeout. The bound is small on purpose: each
/// iteration is an MMIO read (slow path in TCG) — 2M reads fit well within
/// the harness window while a 512 B DMA completes in microseconds.
fn spin_until(f: impl Fn() -> bool) -> bool {
    for _ in 0..2_000_000 {
        if f() {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// Finds the AHCI controller, maps the HBA and locates the first plain ATA
/// port (skipping the ATAPI CD). Returns false (logged) if anything is
/// missing — the caller then has no storage.
pub fn init(hhdm: u64, alloc: &mut dyn PhysicalFrameAllocator) -> bool {
    let (bar5, bus, dev, fun) = match find_ahci() {
        Some(x) => x,
        None => {
            serial::log("[storage] FAIL: no AHCI controller found");
            return false;
        }
    };
    if let Err(e) = paging::map_kernel_mmio(hhdm, HBA_MMIO_VA, bar5, alloc) {
        let mut port = serial::serial();
        let _ = writeln!(port, "[storage] FAIL: BAR5 map: {e:?}");
        return false;
    }
    // SAFETY: static mut, set once during boot init.
    unsafe {
        core::ptr::addr_of_mut!(HBA_VA).write_volatile(HBA_MMIO_VA);
    }

    // AHCI enable; interrupts off (polled spike).
    let mut ghc = hba_rd(REG_GHC);
    ghc |= 0x2; // AE
    ghc &= !0x8000_0000; // IE
    hba_wr(REG_GHC, ghc);

    let pi = hba_rd(REG_PI);
    let ver = hba_rd(0x10); // VS
    for port in 0..32u32 {
        if pi & (1 << port) == 0 {
            continue;
        }
        let det = port_rd(port, REG_PSSTS) & 0xF;
        if det == 0 {
            continue; // no device
        }
        // Force a COMRESET so the device re-delivers its signature. The FIS
        // receive area must be live first (PxFB set + FRE on) — otherwise
        // the D2H FIS carrying the signature is discarded.
        // SAFETY: static mut, written by prepare_frames before init.
        let fis_phys = unsafe { core::ptr::addr_of!(STRUCT_FIS).read_volatile() };
        port_wr(port, REG_PFB, fis_phys as u32);
        let pc = port_rd(port, REG_PCMD);
        port_wr(port, REG_PCMD, pc | 0x10); // FRE on
        port_wr(port, REG_PSERR, 0xFFFF_FFFF);
        port_wr(port, REG_PSCTL, 0x1);
        for _ in 0..200_000 {
            core::hint::spin_loop();
        }
        port_wr(port, REG_PSCTL, 0x0);
        if !spin_until(|| port_rd(port, REG_PSSTS) & 0xF == 3) {
            let mut p = serial::serial();
            let _ = writeln!(p, "[storage] port {port}: link down after COMRESET");
            continue;
        }
        // Wait for the D2H Register FIS (type 0x34) to land, then read it.
        // SAFETY: the frame is ours; the HBA writes it asynchronously.
        let rfis = (fis_phys + hhdm + 0x40) as *const u8;
        if !spin_until(|| unsafe { rfis.read_volatile() } == 0x34) {
            let mut p = serial::serial();
            let _ = writeln!(p, "[storage] port {port}: no D2H FIS after reset");
            continue;
        }
        port_wr(port, REG_PSERR, 0xFFFF_FFFF);
        // The signature arrives in the D2H Register FIS inside the receive
        // area (PxSIG is unreliable on QEMU): lbal/lbam/lbah/secnt classify
        // ATA (01,01,00,01) vs ATAPI (01,01,EB,14).
        // SAFETY: the FIS receive frame is ours, prepared before init; the
        // HBA wrote the D2H FIS at offset 0x40 after the COMRESET.
        let rfis =
            unsafe { (core::ptr::addr_of!(STRUCT_FIS).read_volatile() + hhdm + 0x40) as *const u8 };
        let (lbal, lbam, lbah, scnt) = unsafe {
            (
                rfis.add(4).read_volatile(),
                rfis.add(5).read_volatile(),
                rfis.add(6).read_volatile(),
                rfis.add(12).read_volatile(),
            )
        };
        let mut p = serial::serial();
        let _ = writeln!(
            p,
            "[storage] port {port}: rfis lbal={lbal:#x} lbam={lbam:#x} lbah={lbah:#x} secnt={scnt:#x}"
        );
        // Signature: LBAL=0x01 always; LBAM/LBAH = 14/EB for ATAPI, 0/0 for ATA.
        if lbal == 0x01 && lbam == 0x14 && lbah == 0xEB {
            let mut p = serial::serial();
            let _ = writeln!(p, "[storage] port {port}: ATAPI (boot CD, skipped)");
            continue;
        }
        if lbal != 0x01 || lbam != 0x00 || lbah != 0x00 {
            let mut p = serial::serial();
            let _ = writeln!(
                p,
                "[storage] port {port}: signature ({lbal:#x},{lbam:#x},{lbah:#x},{scnt:#x}) (skipped)"
            );
            continue;
        }
        // First plain ATA port found.
        // SAFETY: static mut, set once during boot init.
        unsafe {
            core::ptr::addr_of_mut!(ATA_PORT).write_volatile(port);
        }
        let mut p = serial::serial();
        let _ = writeln!(
            p,
            "[storage] AHCI {bus:#04x}:{dev:#04x}.{fun} ver={ver:#x}, ATA port {port} (plain ATA)"
        );
        return true;
    }
    serial::log("[storage] FAIL: no plain ATA port present");
    false
}

/// Issues IDENTIFY DEVICE (0xEC) into the caller's frame — used to bring the
/// device to READY after the port COMRESET.
pub fn identify(port: u32, buf_phys: u64) -> bool {
    read_generic(port, 0xEC, 0, 1, buf_phys)
}

/// Issues READ DMA EXT for `count` sectors at `lba` into the caller's frame
/// (`buf_phys`, 4 KiB aligned) via command slot 0. Returns false on timeout
/// or device error. `count` must be 1 (spike) and lba < 2^48.
/// Converts a physical address to its HHDM virtual address.
fn to_va(phys: u64) -> u64 {
    // SAFETY: static mut, read-only snapshot.
    unsafe { phys + core::ptr::addr_of!(HHDM_OFF).read_volatile() }
}

pub fn read_lba(port: u32, lba: u64, count: u32, buf_phys: u64) -> bool {
    read_generic(port, 0x25, lba, count, buf_phys)
}

/// Generic non-NCQ command: builds the H2D FIS and runs it through slot 0.
pub fn read_generic(port: u32, cmd: u8, lba: u64, count: u32, buf_phys: u64) -> bool {
    // Stop the port while reconfiguring the engine.
    let mut pc = port_rd(port, REG_PCMD);
    pc &= !0x1;
    port_wr(port, REG_PCMD, pc);
    if !spin_until(|| port_rd(port, REG_PCMD) & 0x8000 == 0) {
        serial::log("[storage] read: CR never cleared after ST off");
        return false;
    }
    port_wr(port, REG_PCMD, pc & !0x10); // FRE off
    if !spin_until(|| port_rd(port, REG_PCMD) & 0x4000 == 0) {
        serial::log("[storage] read: FR never cleared after FRE off");
        return false;
    }

    // Command list (1 KiB), FIS receive (256 B), command table (1 KiB) —
    // prepared by the caller as three zeroed frames.
    // SAFETY: static mut, written by prepare_frames before any read.
    let (list, fis, table) = unsafe {
        (
            core::ptr::addr_of!(STRUCT_LIST).read_volatile(),
            core::ptr::addr_of!(STRUCT_FIS).read_volatile(),
            core::ptr::addr_of!(STRUCT_TABLE).read_volatile(),
        )
    };
    port_wr(port, REG_PCLB, list as u32);
    port_wr(port, REG_PFB, fis as u32);

    // Command header 0 (32 bytes): DW0 = flags (CFL=5 dwords) | PRDTL=1 in
    // bits [31:16]; CTBA (64-bit) lives at byte offset 8 (DW2/DW3) per the
    // QEMU AHCICmdHdr layout (opts@0, prdtl@2, tbl_addr@8). There is no
    // PxCTBA register — the table address lives in the header.
    let hdr = to_va(list) as *mut u32;
    // SAFETY: the list frame is exclusively ours (allocated in init).
    unsafe {
        hdr.write_volatile(5 | (1 << 16)); // CFL=5, PRDTL=1
        hdr.add(2).write_volatile(table as u32); // CTBA low @8
        hdr.add(3).write_volatile((table >> 32) as u32); // CTBA high @12
    }
    // Command table: H2D FIS (READ DMA EXT) + one PRDT entry.
    // SAFETY: the table frame is exclusively ours (allocated in init).
    unsafe {
        let fis = to_va(table) as *mut u8;
        fis.write_volatile(0x27); // FIS type: Register H2D
                                  // Byte 1 bit 7 = "C" (update command register) — without it QEMU
                                  // treats this as a Set-Device-Bits FIS and never runs the command.
        fis.add(1).write_volatile(0x80);
        fis.add(2).write_volatile(cmd);
        fis.add(3).write_volatile(0); // features low
        fis.add(4).write_volatile((lba & 0xFF) as u8); // LBA low
        fis.add(5).write_volatile(((lba >> 8) & 0xFF) as u8); // LBA mid
        fis.add(6).write_volatile(((lba >> 16) & 0xFF) as u8); // LBA high
                                                               // Device: bit6 = LBA mode, bits 3:0 = LBA 27:24.
        fis.add(7)
            .write_volatile(0x40 | (((lba >> 24) & 0xF) as u8));
        fis.add(8).write_volatile(((lba >> 24) & 0xFF) as u8); // LBA 31:24
        fis.add(9).write_volatile(((lba >> 32) & 0xFF) as u8); // LBA 39:32
        fis.add(10).write_volatile(((lba >> 40) & 0xFF) as u8); // LBA 47:40
        fis.add(11).write_volatile(0); // features high
        fis.add(12).write_volatile((count & 0xFF) as u8);
        fis.add(13).write_volatile((count >> 8) as u8);
        fis.add(14).write_volatile(0);
        fis.add(15).write_volatile(0);
        let prdt = to_va(table + 0x80) as *mut u32;
        prdt.write_volatile(buf_phys as u32);
        prdt.add(1).write_volatile((buf_phys >> 32) as u32);
        // QEMU's AHCI_SG layout: addr@0, reserved@8, flags_size@12 — the
        // DBC (byte count - 1) lives at +12, NOT at +8 like the spec says.
        prdt.add(3).write_volatile(count * 512 - 1); // byte count - 1
    }

    // Clear SERR, restart the engine (FRE then ST).
    port_wr(port, REG_PSERR, 0xFFFF_FFFF);
    let mut pc = port_rd(port, REG_PCMD);
    pc |= 0x10;
    port_wr(port, REG_PCMD, pc);
    pc |= 0x1;
    port_wr(port, REG_PCMD, pc);

    // Issue slot 0 and wait for completion (polled).
    port_wr(port, REG_PCI_CMD, 1);
    if !spin_until(|| port_rd(port, REG_PCI_CMD) & 1 == 0) {
        let mut p = serial::serial();
        let _ = writeln!(
            p,
            "[storage] read: CI never cleared (cmd={:#x} tfd={:#x} ci={:#x})",
            port_rd(port, REG_PCMD),
            port_rd(port, REG_PTFD),
            port_rd(port, REG_PCI_CMD)
        );
        // DEBUG: dump the header/CFIS/PRDT exactly where the HBA reads them.
        let d32 = |off: u64| -> u32 {
            // SAFETY: debug read of our own command frames.
            unsafe { (to_va(list + off) as *const u32).read_volatile() }
        };
        let _ = writeln!(
            p,
            "[storage] hdr dw0={:#x} dw2={:#x} prdtl={:#x}",
            d32(0),
            d32(8),
            d32(12) & 0xFFFF
        );
        for k in 0..5u64 {
            let _ = writeln!(p, "[storage] cfis[{k}] = {:#x}", unsafe {
                (to_va(table + k * 4) as *const u32).read_volatile()
            });
        }
        for k in 0..4u64 {
            let _ = writeln!(p, "[storage] prdt[{k}] = {:#x}", unsafe {
                (to_va(table + 0x80 + k * 4) as *const u32).read_volatile()
            });
        }
        return false;
    }
    let tfd = port_rd(port, REG_PTFD);
    if tfd & (0x1 | 0x88) != 0 {
        // ERR / DRQ / BSY set after completion.
        return false;
    }
    true
}

/// Scratch frames for the command engine, prepared by the caller in `init`
/// via `prepare_frames` (zeroed, 4 KiB aligned each).
static mut HHDM_OFF: u64 = 0;
static mut STRUCT_LIST: u64 = 0;
static mut STRUCT_FIS: u64 = 0;
static mut STRUCT_TABLE: u64 = 0;

/// Zeroes and registers the command-engine frames (must be three distinct
/// allocated 4 KiB frames: list, FIS receive, command table).
pub fn prepare_frames(list: u64, fis: u64, table: u64, hhdm: u64) {
    // SAFETY: static mut, set once during boot init.
    unsafe {
        core::ptr::addr_of_mut!(HHDM_OFF).write_volatile(hhdm);
    }
    for phys in [list, fis, table] {
        // SAFETY: freshly allocated frames, zeroed through the HHDM.
        unsafe {
            core::ptr::write_bytes((hhdm + phys) as *mut u8, 0, 4096);
        }
    }
    // SAFETY: static mut, set once during boot init.
    unsafe {
        core::ptr::addr_of_mut!(STRUCT_LIST).write_volatile(list);
        core::ptr::addr_of_mut!(STRUCT_FIS).write_volatile(fis);
        core::ptr::addr_of_mut!(STRUCT_TABLE).write_volatile(table);
    }
}

/// The ATA port index found by `init` (u32::MAX if none).
pub fn ata_port() -> u32 {
    // SAFETY: static mut, set by init.
    unsafe { core::ptr::addr_of!(ATA_PORT).read_volatile() }
}

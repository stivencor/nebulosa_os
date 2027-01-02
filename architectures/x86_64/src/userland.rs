//! First userspace support (NBL-23): GDT with rings 0/3 + TSS (RSP0), the
//! user-callable syscall gate (int 0x80, DPL=3) and the ring-3 entry via
//! `iretq`.
//!
//! Spike scope (documented for the security review):
//! - Single user process, entered with IF=0: no preemption of userspace yet
//!   (RSP0 is a shared kernel stack; per-process kernel stacks land with the
//!   process model).
//! - No `swapgs`: no per-CPU GS usage in the kernel.
//! - SMAP is cleared if the firmware enabled it: the dispatcher reads the
//!   user buffer through its user VA directly (the real design uses
//!   STAC/CLAC around user-memory access, or a copy via the phys map).
//!
//! The syscall contract (v1 table, NBL-43): `rax=1` → write (rdi = user VA
//! of an u64 counter), `rax=2` → get_ticks, `rax=3` → exit. Unknown nr
//! returns u64::MAX in rax (controlled error). After 3 writes the dispatcher
//! rewrites the CPU-pushed return frame to land in the kernel
//! (`x86_64_user_resume`), which proves kernel control is regained safely.

use crate::serial;
use core::arch::asm;
use core::fmt::Write;
use hal::ipc::{IpcTable, Msg, MSG_WORDS};
use x86_64::instructions::segmentation::{Segment, CS, DS, ES, SS};
use x86_64::instructions::tables::load_tss;
use x86_64::registers::control::{Cr4, Cr4Flags};
use x86_64::structures::gdt::{Descriptor, GlobalDescriptorTable, SegmentSelector};
use x86_64::structures::tss::TaskStateSegment;
use x86_64::VirtAddr;

const KERNEL_STACK_SIZE: usize = 16 * 1024;

#[repr(align(16))]
struct AlignedStack<const N: usize>([u8; N]);

/// Kernel stack for ring3 → ring0 entry: the CPU loads RSP from TSS.RSP0 on
/// every privilege-level change through a gate.
static mut RSP0_STACK: AlignedStack<KERNEL_STACK_SIZE> = AlignedStack([0; KERNEL_STACK_SIZE]);

/// Kernel landing stack for the rewritten exit frame (`x86_64_user_resume`).
static mut RESUME_STACK: AlignedStack<4096> = AlignedStack([0; 4096]);

/// Dedicated IST stack for the double-fault handler (NBL-45): guarantees the
/// #DF entry runs even when the faulting context has a broken stack.
static mut DF_STACK: AlignedStack<4096> = AlignedStack([0; 4096]);

// Both must outlive every use: `GlobalDescriptorTable::load` takes &'static.
static mut GDT: Option<GlobalDescriptorTable> = None;
static mut TSS: Option<TaskStateSegment> = None;
static mut KERNEL_CS: u64 = 0;
static mut KERNEL_SS: u64 = 0;

/// Selectors for entering ring 3 (both with RPL=3).
pub struct UserSelectors {
    pub code: SegmentSelector,
    pub data: SegmentSelector,
}

extern "C" {
    fn x86_64_syscall_entry();
    fn x86_64_user_resume();
}

/// Builds and loads the GDT (kernel + user segments + TSS with RSP0), reloads
/// the segment registers, and installs the int-0x80 syscall gate (the ONLY
/// DPL=3 IDT entry — every other vector stays kernel-only).
pub fn init() -> UserSelectors {
    // SAFETY: single-core boot path; the statics below are exclusively
    // initialized here and never reassigned. IRQs stay masked across the
    // GDT/TSS/segment surgery: a timer IRQ in the middle would enter the IDT
    // with half-reloaded segment state.
    unsafe {
        x86_64::instructions::interrupts::disable();
        let rsp0_top =
            VirtAddr::from_ptr(core::ptr::addr_of!(RSP0_STACK)) + KERNEL_STACK_SIZE as u64;
        let mut tss = TaskStateSegment::new();
        tss.privilege_stack_table[0] = rsp0_top;
        // NBL-45: IST[0] backs the #DF handler (see interrupts.rs).
        tss.interrupt_stack_table[0] = VirtAddr::from_ptr(core::ptr::addr_of!(DF_STACK)) + 4096u64;
        TSS = Some(tss);
        let tss_ref: &TaskStateSegment = (&*core::ptr::addr_of!(TSS)).as_ref().unwrap();

        let mut gdt = GlobalDescriptorTable::new();
        let kcode = gdt.append(Descriptor::kernel_code_segment());
        let kdata = gdt.append(Descriptor::kernel_data_segment());
        let ucode = gdt.append(Descriptor::user_code_segment());
        let udata = gdt.append(Descriptor::user_data_segment());
        let tss_sel = gdt.append(Descriptor::tss_segment(tss_ref));
        GDT = Some(gdt);
        let gdt_ref: &GlobalDescriptorTable = (&*core::ptr::addr_of!(GDT)).as_ref().unwrap();
        gdt_ref.load();

        // Reload the segment registers: after lgdt the previous (Limine)
        // selectors point outside the new GDT limit.
        CS::set_reg(kcode);
        // Every IDT gate was built at the first IDT.load() with Limine's
        // CS; after the new GDT that selector is invalid, so ALL gates must
        // be repointed to OUR kernel CS (NBL-50: only patching 0x80 left the
        // #PF gate dead - a ring-3 fault double-faulted silently).
        for v in 0..=255u16 {
            crate::interrupts::patch_gate_cs(v as u8, kcode);
        }
        DS::set_reg(kdata);
        ES::set_reg(kdata);
        SS::set_reg(kdata);
        load_tss(tss_sel);

        KERNEL_CS = kcode.0 as u64;
        KERNEL_SS = kdata.0 as u64;

        // SMAP/SMEP (NBL-48): the strategy requires both active with
        // userspace. The dispatcher wraps every user-memory access in
        // STAC/CLAC; a wild kernel access to a user VA now faults.
        let mut cr4 = Cr4::read();
        cr4.insert(Cr4Flags::SUPERVISOR_MODE_ACCESS_PREVENTION);
        cr4.insert(Cr4Flags::SUPERVISOR_MODE_EXECUTION_PROTECTION);
        Cr4::write(cr4);
        serial::log("[user] SMEP+SMAP enabled (STAC/CLAC at user accesses)");

        // RPL=3 on both user selectors (mandatory for iretq to ring 3).
        let mut code = ucode;
        let mut data = udata;
        code.set_rpl(x86_64::PrivilegeLevel::Ring3);
        data.set_rpl(x86_64::PrivilegeLevel::Ring3);
        UserSelectors { code, data }
    }
}

/// The address of the asm syscall stub, for the IDT gate (DPL=3).
pub fn syscall_entry_addr() -> VirtAddr {
    // SAFETY: reading the address of the asm stub; no call is made.
    let f: unsafe extern "C" fn() = x86_64_syscall_entry;
    VirtAddr::new(f as *const () as u64)
}

/// Enters the userspace process: iretq to ring 3 with the given code/stack.
///
/// # Safety
/// `entry`/`stack` must be mapped in the ACTIVE address space (user pages,
/// code executable, stack writable); the process never returns — the exit
/// path resumes in `x86_64_user_resume`.
pub unsafe fn enter_user(sel: &UserSelectors, entry: u64, stack: u64) -> ! {
    // SAFETY: selectors are valid GDT entries with RPL=3; the pushed frame is
    // the canonical ring-3 entry (SS, RSP, RFLAGS, CS, RIP).
    unsafe {
        asm!(
            "mov rax, {ud}",
            "push rax",
            "mov rax, {ust}",
            "push rax",
            "mov rax, 2", // RFLAGS: IF=0 (IOPL=0: no port I/O from ring 3)
            "push rax",
            "mov rax, {uc}",
            "push rax",
            "mov rax, {rip}",
            "push rax",
            "iretq",
            ud = in(reg) sel.data.0 as u64,
            ust = in(reg) stack,
            uc = in(reg) sel.code.0 as u64,
            rip = in(reg) entry,
            options(noreturn)
        );
    }
}

/// GP registers saved by the syscall stub (pushed in reverse, so the struct
/// order matches ascending memory: rax at [rsp+0]).
#[repr(C)]
#[derive(Clone, Copy)]
struct SyscallRegs {
    rax: u64,
    rdi: u64,
    rsi: u64,
    rdx: u64,
    rcx: u64,
    r8: u64,
    r9: u64,
    r10: u64,
    r11: u64,
}

impl SyscallRegs {
    const fn zeroed() -> Self {
        SyscallRegs {
            rax: 0,
            rdi: 0,
            rsi: 0,
            rdx: 0,
            rcx: 0,
            r8: 0,
            r9: 0,
            r10: 0,
            r11: 0,
        }
    }
}

/// Syscall numbers (v1 table — NBL-43/NBL-44).
const NR_WRITE: u64 = 1;
const NR_GET_TICKS: u64 = 2;
const NR_EXIT: u64 = 3;
const NR_IPC_SEND: u64 = 4;
const NR_IPC_RECV: u64 = 5;
const NR_YIELD: u64 = 6;
/// Return value for unimplemented syscalls (controlled error, no panic).
const SYSCALL_ERR: u64 = u64::MAX;

/// Kernel-side IPC endpoints (NBL-44). Static, no alloc: the table owns
/// fixed-capacity rings; `ipc_init` creates the smoke's endpoint and the
/// fs service's endpoint (NBL-45).
static mut IPC_TABLE: IpcTable = IpcTable::new();

/// The fs service endpoint (NBL-45): requests [op, name..] in, responses
/// [status, len, content..] out, both guarded by FS_TOKEN.
const FS_EP: usize = 1;
const FS_TOKEN: u64 = 43;
const FS_OP_READ: u64 = 1;

/// FS service read callback registered by the kernel: (name, buf) -> bytes.
pub type FsReadFn = fn(&str, &mut [u8]) -> Result<usize, ()>;
static mut FS_SERVICE: Option<FsReadFn> = None;

/// A framebuffer probe: (base physical, hhdm, (offset, expected) pairs).
type FbProbe = (u64, u64, [(u64, u32); 4]);

/// Userspace framebuffer probe (NBL-54): framebuffer base physical address,
/// HHDM offset and the (byte-offset, expected-u32) pairs the kernel verifies
/// at smoke termination — the process wrote them from ring 3.
static mut FB_PROBE: Option<FbProbe> = None;

/// Registers the userspace-framebuffer verification probe.
pub fn set_fb_probe(base_phys: u64, hhdm: u64, checks: [(u64, u32); 4]) {
    // SAFETY: static mut, single-core boot, called before userspace exists.
    unsafe { core::ptr::addr_of_mut!(FB_PROBE).write(Some((base_phys, hhdm, checks))) };
}

/// The (process, cr2, error-code) triple the smoke EXPECTS to fault
/// (NBL-54 isolation): e.g. process B reading the framebuffer VA it does
/// not have mapped (user read of a not-present page = error code 0x4).
static mut EXPECTED_FAULT: Option<(usize, u64, u64)> = None;

/// Registers the expected contained fault, turning its occurrence into a
/// positive isolation check (cr2 and the error code must match exactly).
pub fn set_expected_fault(proc_id: usize, cr2: u64, err: u64) {
    // SAFETY: static mut, single-core boot, called before userspace exists.
    unsafe { core::ptr::addr_of_mut!(EXPECTED_FAULT).write(Some((proc_id, cr2, err))) };
}

/// Reads the probe pixels through the HHDM and compares them with the
/// registered expectations. No probe registered = vacuously true.
fn fb_verify() -> bool {
    // SAFETY: statics, single-core, IF=0 in the dispatcher; the reads hit
    // the kernel-half HHDM mapping of the framebuffer.
    unsafe {
        let Some((base, hhdm, checks)) = *core::ptr::addr_of!(FB_PROBE) else {
            return true;
        };
        checks
            .iter()
            .all(|(off, want)| ((hhdm + base + off) as *const u32).read_volatile() == *want)
    }
}

/// Registers the fs service's read backend (the kernel ramfs).
pub fn set_fs_service(f: FsReadFn) {
    // SAFETY: static mut, single-core boot, called before userspace exists.
    unsafe { core::ptr::addr_of_mut!(FS_SERVICE).write(Some(f)) };
}

/// Saved ring-3 context of a switched-out process (NBL-46): the 9 GP regs
/// saved by the stub plus the CPU-pushed iretq frame below them.
#[derive(Clone, Copy)]
struct ProcSave {
    regs: SyscallRegs,
    frame: [u64; 5], // RIP, CS, RFLAGS, RSP, SS
}

impl ProcSave {
    const fn zeroed() -> Self {
        ProcSave {
            regs: SyscallRegs {
                rax: 0,
                rdi: 0,
                rsi: 0,
                rdx: 0,
                rcx: 0,
                r8: 0,
                r9: 0,
                r10: 0,
                r11: 0,
            },
            frame: [0; 5],
        }
    }
}

/// Multi-process state (NBL-46): two ring-3 processes, cooperative switching
/// via the yield syscall. Only one process is inside the kernel at a time
/// (IF=0, single core), so the shared RSP0 stack is safe in this model.
static mut PROC_SPACES: [Option<crate::paging::AddressSpace>; 3] = [None, None, None];
static mut PROC_SAVE: [ProcSave; 3] = [ProcSave::zeroed(), ProcSave::zeroed(), ProcSave::zeroed()];
static mut PROC_BOOT: Option<crate::paging::AddressSpace> = None;
static mut PROC_CURRENT: usize = 0;
static mut PROC_WRITE_COUNTS: [u64; 3] = [0; 3];
static mut PROC_STARTED: [bool; 3] = [false, false, false];
static mut PROC_ENTRY: u64 = 0;
static mut PROC_STACK_TOP: u64 = 0;
static mut PROC_USER_CS: u64 = 0;
static mut PROC_USER_SS: u64 = 0;

/// Registers the two user processes' address spaces, the boot space (for the
/// kernel tail) and the entry/stack for the not-yet-started process.
pub fn proc_init(
    a: crate::paging::AddressSpace,
    b: crate::paging::AddressSpace,
    c: crate::paging::AddressSpace,
    boot: crate::paging::AddressSpace,
    user_sel: &UserSelectors,
    entry: u64,
    stack_top: u64,
) {
    // SAFETY: static mut, single-core boot, called before userspace exists.
    unsafe {
        *core::ptr::addr_of_mut!(PROC_SPACES[0]) = Some(a);
        *core::ptr::addr_of_mut!(PROC_SPACES[1]) = Some(b);
        *core::ptr::addr_of_mut!(PROC_SPACES[2]) = Some(c);
        *core::ptr::addr_of_mut!(PROC_BOOT) = Some(boot);
        *core::ptr::addr_of_mut!(PROC_ENTRY) = entry;
        *core::ptr::addr_of_mut!(PROC_STACK_TOP) = stack_top;
        *core::ptr::addr_of_mut!(PROC_USER_CS) = user_sel.code.0 as u64;
        *core::ptr::addr_of_mut!(PROC_USER_SS) = user_sel.data.0 as u64;
    }
}

/// The address space of process `i` (for the boot path's initial switch).
pub fn proc_space(i: usize) -> crate::paging::AddressSpace {
    // SAFETY: statics, registered by proc_init before userspace exists.
    unsafe { PROC_SPACES[i].unwrap() }
}

/// Loads the saved ring-3 context of process `i` over the live stub frame
/// (regs at `regs`, iretq frame right above). The stub's pops + iretq then
/// resume that process.
///
/// # Safety
/// `regs` must point at the stub's saved regs on the RSP0 stack; process `i`
/// must have a saved (or crafted-initial) context.
unsafe fn proc_restore(regs: &mut SyscallRegs, i: usize) {
    // SAFETY: statics, single-core, IF=0 in the dispatcher.
    unsafe {
        let s = PROC_SAVE[i];
        *regs = s.regs;
        let frame = (regs as *const SyscallRegs).byte_add(72) as *mut u64;
        for (k, w) in s.frame.iter().enumerate() {
            frame.add(k).write_volatile(*w);
        }
        *core::ptr::addr_of_mut!(PROC_CURRENT) = i;
        PROC_STARTED[i] = true;
        PROC_SPACES[i].unwrap().switch_to();
    }
}

/// Creates the IPC endpoints: 0 = generic smoke (token 42), 1 = fs service.
pub fn ipc_init() {
    // SAFETY: static mut, single-core boot, called before userspace exists.
    let t = unsafe { core::ptr::addr_of_mut!(IPC_TABLE).as_mut().expect("ipc") };
    t.create(0, 42).expect("ipc endpoint 0");
    t.create(FS_EP, FS_TOKEN).expect("ipc endpoint 1");
}

/// The fs service (NBL-45): pops the request the client just queued on the
/// service endpoint and queues the response in its place. Synchronous v1 —
/// the service runs inline in the client's send; it moves to a userspace
/// process with the multi-process model.
fn fs_service(t: &mut IpcTable, req: Msg) {
    // The request is present: this runs right after a successful send.
    let _ = t.recv(FS_EP, FS_TOKEN);
    let mut rsp: Msg = [0; MSG_WORDS];
    if req[0] == FS_OP_READ {
        // The name is 24 bytes packed into words 1..4, NUL-trimmed.
        let mut name = [0u8; 24];
        for (i, w) in req[1..4].iter().enumerate() {
            name[i * 8..(i + 1) * 8].copy_from_slice(&w.to_le_bytes());
        }
        let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
        let name = core::str::from_utf8(&name[..end]).unwrap_or("");
        let mut buf = [0u8; 16];
        let f = unsafe { core::ptr::addr_of!(FS_SERVICE).read() };
        match f.and_then(|f| f(name, &mut buf).ok()) {
            Some(n) => {
                rsp[0] = 0; // ok
                rsp[1] = n as u64;
                rsp[2] = u64::from_le_bytes(buf[0..8].try_into().unwrap_or([0; 8]));
                rsp[3] = u64::from_le_bytes(buf[8..16].try_into().unwrap_or([0; 8]));
            }
            None => rsp[0] = 2, // not found / backend error
        }
    } else {
        rsp[0] = 1; // unsupported op
    }
    let mut port = serial::serial();
    let _ = writeln!(
        port,
        "[fssvc] op={} name-read -> status={} len={}",
        req[0], rsp[0], rsp[1]
    );
    let _ = t.send(FS_EP, FS_TOKEN, rsp);
}

/// IPC syscall body (args: rdi=ep id, rsi=token, rdx=user buf, r10=words).
/// Returns 0 on success, SYSCALL_ERR on any denial (controlled error).
fn ipc_syscall(regs: &SyscallRegs, recv: bool) -> u64 {
    let ep = regs.rdi as usize;
    let token = regs.rsi;
    let ptr = regs.rdx;
    let words = regs.r10 as usize;
    if words != MSG_WORDS || !is_user_ptr(ptr, (words * 8) as u64) {
        return SYSCALL_ERR;
    }
    // SAFETY: static mut, single-core boot, IF=0 in the dispatcher.
    let t = unsafe { core::ptr::addr_of_mut!(IPC_TABLE).as_mut().expect("ipc") };
    if recv {
        match t.recv(ep, token) {
            Ok(m) => {
                // SAFETY: user-range pointer, mapped in the process tables.
                let dst = ptr as *mut u64;
                with_user_access(|| {
                    for (i, w) in m.iter().enumerate() {
                        unsafe { dst.add(i).write_volatile(*w) };
                    }
                });
                let mut port = serial::serial();
                let _ = writeln!(port, "[ipc] recv ep={ep} msg={m:?}");
                0
            }
            Err(e) => {
                let mut port = serial::serial();
                let _ = writeln!(port, "[ipc] recv ep={ep} DENIED: {e:?}");
                SYSCALL_ERR
            }
        }
    } else {
        let mut msg: Msg = [0; MSG_WORDS];
        // SAFETY: user-range pointer, mapped in the process tables.
        let src = ptr as *const u64;
        with_user_access(|| {
            for (i, w) in msg.iter_mut().enumerate() {
                *w = unsafe { src.add(i).read_volatile() };
            }
        });
        match t.send(ep, token, msg) {
            Ok(()) => {
                if ep == FS_EP {
                    // The fs service consumes the request and queues the
                    // response before the client's recv.
                    fs_service(t, msg);
                }
                let mut port = serial::serial();
                let _ = writeln!(port, "[ipc] send ep={ep} msg={msg:?}");
                0
            }
            Err(e) => {
                let mut port = serial::serial();
                let _ = writeln!(port, "[ipc] send ep={ep} DENIED: {e:?}");
                SYSCALL_ERR
            }
        }
    }
}

/// Validates that a user pointer falls within the user VA range (below the
/// kernel half). The page tables provide the real security; this check is
/// the kernel-side sanity gate before any pointer dereference.
fn is_user_ptr(ptr: u64, len: u64) -> bool {
    const USER_BASE: u64 = 0x4000_0000;
    const USER_LIMIT: u64 = 0x5000_0000;
    ptr >= USER_BASE && ptr.checked_add(len).is_some_and(|end| end <= USER_LIMIT)
}

/// Runs `f` with SMAP temporarily disabled (STAC..CLAC): the only sanctioned
/// window in which the kernel may touch user VAs (NBL-48).
fn with_user_access<R>(f: impl FnOnce() -> R) -> R {
    // SAFETY: STAC is immediately followed by CLAC in this frame; `f` cannot
    // unwind past it (no panics on this path — errors are returned values).
    unsafe {
        core::arch::asm!("stac", options(nomem, nostack, preserves_flags));
    }
    let r = f();
    // SAFETY: pairs with the STAC above, re-arming SMAP.
    unsafe {
        core::arch::asm!("clac", options(nomem, nostack, preserves_flags));
    }
    r
}

/// Writes a return value into the saved rax (visible to the user after
/// iretq).
fn set_return(regs: &mut SyscallRegs, val: u64) {
    regs.rax = val;
}

/// Rewrites the CPU-pushed return frame so the next iretq lands in the
/// kernel (x86_64_user_resume) instead of returning to ring 3.
fn terminate_to_kernel(regs: &mut SyscallRegs) {
    // SAFETY: the frame is [RIP, CS, RFLAGS, RSP, SS] right above the saved
    // regs; RSP0 stack is exclusively ours in the handler.
    unsafe {
        let frame = (regs as *const SyscallRegs).byte_add(72) as *mut u64;
        write_kernel_frame(frame);
    }
}

/// The smoke's process names (A/B/C for N=3).
fn proc_name(i: usize) -> &'static str {
    match i {
        0 => "A",
        1 => "B",
        _ => "C",
    }
}

/// Rewrites a CPU-pushed iretq frame `[RIP, CS, RFLAGS, RSP, SS]` at `frame`
/// to land in the kernel tail (`x86_64_user_resume`).
///
/// # Safety
/// `frame` must point at a live iretq frame on a kernel stack exclusively
/// owned by the caller (RSP0 in the dispatcher, or the fault frame in the
/// page-fault handler).
unsafe fn write_kernel_frame(frame: *mut u64) {
    // SAFETY: per the contract above; five volatile word writes.
    unsafe {
        frame.write_volatile(x86_64_user_resume as *const () as u64);
        frame.add(1).write_volatile(KERNEL_CS);
        frame.add(2).write_volatile(0x2); // RFLAGS, IF=0
        let resume_top = VirtAddr::from_ptr(core::ptr::addr_of!(RESUME_STACK)) + 4096u64;
        frame.add(3).write_volatile(resume_top.as_u64());
        frame.add(4).write_volatile(KERNEL_SS);
    }
}

/// Handles a ring-3 page fault (NBL-49): logs the fault (process, RIP, CR2)
/// and rewrites the CPU frame to land in the kernel tail, containing the
/// fault instead of panicking the kernel. Returns true when the OTHER
/// process completed its write quota (controlled termination = success).
///
/// # Safety
/// `frame` must point at the faulting iretq frame (see write_kernel_frame).
pub unsafe fn handle_user_fault(frame: *mut u64, rip: u64, cr2: u64, err: u64) -> bool {
    // SAFETY: statics, single-core, IF=0 in the fault handler.
    unsafe {
        let cur = *core::ptr::addr_of!(PROC_CURRENT);
        let counts = core::ptr::addr_of_mut!(PROC_WRITE_COUNTS).as_mut().unwrap();
        let mut port = serial::serial();
        let _ = writeln!(
            port,
            "[fault] proc {} page fault (rip={rip:#x} cr2={cr2:#x}) - process terminated",
            proc_name(cur)
        );
        // NBL-54: verify the userspace framebuffer writes on this exit path
        // too (the faulting process may terminate the smoke first).
        let fb_ok = fb_verify();
        let _ = writeln!(port, "[fbu] userspace fb readback: ok={fb_ok}");
        // NBL-54 isolation: if an expected fault was registered, the faulting
        // process and CR2 must match exactly (e.g. B writing to the
        // framebuffer VA it does not have mapped).
        let iso_ok = match *core::ptr::addr_of!(EXPECTED_FAULT) {
            Some((p, c, e)) => {
                let m = p == cur && c == cr2 && e == err;
                let _ = writeln!(
                    port,
                    "[iso] fb access denied: expected proc={} cr2={c:#x} err={e:#x} match={m}",
                    proc_name(p)
                );
                m
            }
            None => true,
        };
        // Every OTHER process must have met the write quota.
        let others_done = (0..3).all(|i| i == cur || counts[i] >= 2);
        write_kernel_frame(frame);
        others_done && fb_ok && iso_ok
    }
}

/// The syscall dispatcher: runs on the RSP0 kernel stack, ring 0, IF=0.
/// Table-driven (NBL-43): each nr maps to a controlled handler; unknown nr
/// returns a controlled error in rax (no panic, no escalation).
extern "C" fn syscall_dispatch(regs: &mut SyscallRegs) {
    match regs.rax {
        NR_WRITE => {
            let ptr = regs.rdi;
            if !is_user_ptr(ptr, 8) {
                set_return(regs, SYSCALL_ERR);
                return;
            }
            // SAFETY: the pointer is in the user range and mapped (the
            // process's page tables protect kernel memory).
            let n = with_user_access(|| unsafe { (ptr as *const u64).read_volatile() });
            // SAFETY: statics, single-core, IF=0 in the dispatcher.
            let (cur, all_done) = unsafe {
                let cur = *core::ptr::addr_of!(PROC_CURRENT);
                let counts = core::ptr::addr_of_mut!(PROC_WRITE_COUNTS).as_mut().unwrap();
                counts[cur] += 1;
                let all = (0..3).all(|i| counts[i] >= 2);
                (cur, all)
            };
            let mut port = serial::serial();
            let _ = writeln!(port, "[user] proc {} write n={n}", proc_name(cur));
            set_return(regs, n);
            if all_done {
                // NBL-54: verify the userspace framebuffer writes before
                // ending the smoke.
                let ok = fb_verify();
                {
                    let mut port = serial::serial();
                    let _ = writeln!(port, "[fbu] userspace fb readback: ok={ok}");
                }
                if !ok {
                    crate::exit_qemu(crate::QemuExitCode::Failed);
                }
                terminate_to_kernel(regs);
            }
        }
        NR_GET_TICKS => {
            set_return(regs, crate::timer::ticks());
        }
        NR_IPC_SEND => {
            let r = ipc_syscall(regs, false);
            set_return(regs, r);
        }
        NR_IPC_RECV => {
            let r = ipc_syscall(regs, true);
            set_return(regs, r);
        }
        NR_YIELD => {
            // Cooperative switch (NBL-46): save the current ring-3 context,
            // then restore the other process's — crafting its initial frame
            // if it has never run. CR3 switches before the stub's iretq.
            // SAFETY: statics, single-core, IF=0 in the dispatcher.
            unsafe {
                let cur = *core::ptr::addr_of!(PROC_CURRENT);
                let frame = (regs as *const SyscallRegs).byte_add(72) as *const u64;
                let mut f = [0u64; 5];
                for (k, w) in f.iter_mut().enumerate() {
                    *w = frame.add(k).read_volatile();
                }
                PROC_SAVE[cur] = ProcSave {
                    regs: *regs,
                    frame: f,
                };
                let next = (cur + 1) % 3;
                if !PROC_STARTED[next] {
                    // Craft the initial ring-3 frame for the first run.
                    let entry = *core::ptr::addr_of!(PROC_ENTRY);
                    let top = *core::ptr::addr_of!(PROC_STACK_TOP);
                    let cs = *core::ptr::addr_of!(PROC_USER_CS);
                    let ss = *core::ptr::addr_of!(PROC_USER_SS);
                    PROC_SAVE[next] = ProcSave {
                        regs: SyscallRegs::zeroed(),
                        frame: [entry, cs, 0x2, top, ss],
                    };
                }
                proc_restore(regs, next);
            }
        }
        NR_EXIT => {
            terminate_to_kernel(regs);
        }
        other => {
            // Controlled error: unknown syscalls return an error code in
            // rax without crashing the process.
            set_return(regs, SYSCALL_ERR);
            let mut port = serial::serial();
            let _ = writeln!(port, "[user] unknown syscall nr={other} (error returned)");
        }
    }
}

/// NBL-71: post-smoke continuation. CI/mkiso polls `[ready]` on serial and
/// terminates QEMU itself; without the isa-debug-exit device (VirtualBox,
/// real hardware) writing 0xf4 freezes the vCPU (FDC DMA port), so the
/// kernel registers this hook and boots into the interactive session here.
static mut SESSION_HOOK: Option<fn() -> !> = None;

pub fn set_session_hook(f: fn() -> !) {
    // SAFETY: static mut, single-core boot, called before userspace exists.
    unsafe { core::ptr::addr_of_mut!(SESSION_HOOK).write(Some(f)) };
}

/// Kernel-side tail of the user smoke: reached only via the rewritten frame.
extern "Rust" fn user_smoke_after() {
    // SAFETY: statics, single-core; the boot space was registered in
    // proc_init and the kernel half is identical in every space.
    unsafe {
        if let Some(boot) = (*core::ptr::addr_of!(PROC_BOOT)).as_ref() {
            boot.switch_to();
        }
    }
    serial::log("[user] kernel regained control after userspace round-trips");
    serial::log("[ready]");
    // SAFETY: static mut, registered once during boot init.
    match unsafe { *core::ptr::addr_of!(SESSION_HOOK) } {
        Some(f) => f(),
        None => crate::exit_qemu(crate::QemuExitCode::Success),
    }
}

core::arch::global_asm!(
    ".section .text.userland, \"ax\"",
    // int 0x80 entry: the CPU switched to RSP0 and pushed SS,RSP,RFLAGS,CS,RIP.
    // Save the GP registers the contract uses (plus clobbers), dispatch, drop
    // the saves and iretq — the frame may have been rewritten by the dispatcher.
    ".global x86_64_syscall_entry",
    "x86_64_syscall_entry:",
    "push r11",
    "push r10",
    "push r9",
    "push r8",
    "push rcx",
    "push rdx",
    "push rsi",
    "push rdi",
    "push rax",
    "mov rdi, rsp",
    "call {dispatch}",
    // Restore the saved GP registers so the dispatcher's return value
    // (saved rax) is visible to the user after iretq.
    "pop rax",
    "pop rdi",
    "pop rsi",
    "pop rdx",
    "pop rcx",
    "pop r8",
    "pop r9",
    "pop r10",
    "pop r11",
    "iretq",
    // Kernel landing for the rewritten exit frame (RSP = RESUME_STACK top).
    "x86_64_user_resume:",
    "call {after}",
    "hlt", // unreachable: user_smoke_after exits QEMU
    dispatch = sym syscall_dispatch,
    after = sym user_smoke_after,
);

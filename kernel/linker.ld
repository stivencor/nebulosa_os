/* Limine boot path (ADR-0002): higher-half x86_64 kernel.
 * Limine maps higher-half kernels through its HHDM; the .limine_requests
 * section must land inside a PT_LOAD segment (explicit placement below). */
ENTRY(_start)

SECTIONS {
    . = 0xffffffff80000000;

    /* Order per the official Limine test kernel linker script:
     * start marker -> requests (incl. base revision tag) -> end marker. */
    .limine_requests : ALIGN(8) {
        KEEP(*(.limine_requests_start_marker))
        KEEP(*(.limine_requests))
        KEEP(*(.limine_requests_end_marker))
    }

    /* AArch64 VBAR_EL1 requires 2 KiB alignment. This output section must
     * precede the generic .text rule — linker scripts match first-wins and
     * `.text.*` would otherwise swallow `.text.exceptions`. */
    .text.exceptions : ALIGN(0x10000) {
        KEEP(*(.text.exceptions))
    }

    /* Limine's AArch64 ELF loader rejects PHDRs with different permissions
     * sharing a 64 KiB page: every permission change aligns to 0x10000. */
    .text : ALIGN(0x10000) {
        *(.text .text.*)
    }

    .rodata : ALIGN(0x10000) {
        *(.rodata .rodata.*)
    }

    .data : ALIGN(0x10000) {
        *(.data .data.*)
    }

    .bss : ALIGN(0x10000) {
        *(.bss .bss.*)
        *(COMMON)
    }

    /DISCARD/ : {
        *(.eh_frame*)
        *(.note .note.*)
    }
}

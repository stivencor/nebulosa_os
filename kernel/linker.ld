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

    .text : ALIGN(4K) {
        *(.text .text.*)
    }

    .rodata : ALIGN(4K) {
        *(.rodata .rodata.*)
    }

    .data : ALIGN(4K) {
        *(.data .data.*)
    }

    .bss : ALIGN(4K) {
        *(.bss .bss.*)
        *(COMMON)
    }

    /DISCARD/ : {
        *(.eh_frame*)
        *(.note .note.*)
    }
}

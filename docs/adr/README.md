# Architecture Decision Records

| ADR | Título | Estado | Fecha |
|---|---|---|---|
| [0001](0001-workspace-rust-no-std.md) | Workspace Rust `no_std` propio y modular | aceptado | 2026-12-17 |
| [0002](0002-boot-strategy.md) | Estrategia de arranque x86_64/AArch64 (Limine elegido) | aceptado | 2026-12-17 |
| [0003](0003-kernel-architecture-hal.md) | Núcleo monolítico modular + servicios userspace; HAL por traits | propuesto | 2026-12-17 |
| [0004](0004-memory-management.md) | Gestión de memoria: frames, paginación, heap y address spaces | propuesto | 2026-12-17 |
| [0005](0005-process-scheduler-ipc.md) | Procesos, hilos, scheduler e IPC | propuesto | 2026-12-17 |
| [0006](0006-storage-filesystem.md) | Almacenamiento y filesystem (ramfs → FAT32) | propuesto | 2026-12-17 |
| [0007](0007-graphics-subsystem.md) | Gráficos: framebuffer GOP, blitter propio, compositor userspace | propuesto | 2026-12-17 |
| [0008](0008-toolchain-qemu-ci.md) | Toolchain fijado, QEMU y CI por arquitectura | aceptado | 2026-12-17 |
| [0009](0009-aarch64-exception-frames-el1h.md) | Frames de excepción AArch64 autónomos (SPSR/ELR en frame, SP por banco) | aceptado | 2026-12-21 |

Plantilla: [template.md](template.md). Un ADR pasa a `aceptado` tras el spike/prueba que lo valida; `obsoleto`/`reemplazado-por-XXXX` conserva el histórico.

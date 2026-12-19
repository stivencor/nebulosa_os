# Dependencias externas — política y candidatas

Estado: **propuestas sin verificar en compilación** (no hay toolchain instalado todavía). Ninguna dependencia se añade sin: licencia permisiva (MIT/Apache-2.0/BSD), mantenimiento activo, `no_std` si va al kernel, y entrada en esta tabla con justificación.

## Política

- Mínimo de dependencias en el kernel; preferir código propio pequeño a crate grande.
- Fijar versiones (`Cargo.lock` versionado para el workspace).
- Auditar: `cargo audit` en CI + revisión de advisories; prohibido depender de crates yanked/retirados sin ADR.
- Actualizaciones menores: en la rama del trabajo; **mayores**: tarea Jira propia con análisis de breaking changes.
- Documentación de API verificada vía Context7/docs oficiales antes de adoptar (nunca de memoria).

## Candidatas (a validar en Fase 1/2 con spike)

| Dependencia | Uso | Estado | Nota verificada |
|---|---|---|---|
| `bootloader` / `bootloader_api` (rust-osdev) | Arranque x86_64 BIOS/UEFI | Propuesta ADR-0002 | `BootInfo`: mapa de memoria + framebuffer; `entry_point!` (Context7, repo oficial) |
| `uefi` (uefi-rs) | Bootloader EFI propio AArch64 (y x86_64) | Propuesta ADR-0002 | GOP, `memory_map`, `exit_boot_services` (Context7) |
| Limine (protocolo + binarios) | **Vía de arranque elegida (ADR-0002)** | Verificada con boot: `LIMINE SPIKE OK` (v12.12.0, SHA256 pinneado) | Multarquitectura (BOOTX64/BOOTAA64), spec pública base rev 6; binaries BSD-2-Clause |
| `limine` crate 0.6.5 | Interfaz Rust del protocolo (no_std, 891 líneas, MIT/Apache) | Verificada con boot | Fork reciente (`limine-boot-rust`); si se abandona, el protocolo se implementa a mano |
| Vector table AArch64 (NBL-17) | **Implementación propia** (sin crate): 16 stubs + ESR decode, ~200 líneas | Verificada con boot (BRK manejado) | Decisión: `aarch64-cpu` y similares añaden dependencia para algo que el spike ya cubre; se reevalúa al integrar GIC/timer (Fase 9) |
| `x86_64` (phil-opp) vía `bootloader_api` | Tipos de paginación/registros x86_64 | Propuesta | El crate `bootloader_api` ya lo expone; uso directo a decidir |
| crate(s) AArch64 (`aarch64-cpu` u otros) | Registros/paginación AArch64 | **Sin verificar** | Investigar en Fase 8 con Context7 antes de adoptar |
| Allocator (p. ej. `linked_list_allocator`) | Heap del núcleo | A evaluar vs implementación propia pequeña | Decisión en ADR-0004 al implementar Fase 5 |

## Herramientas externas (no crates)

| Herramienta | Uso | Estado |
|---|---|---|
| rustup + targets `*-unknown-none`, `*-unknown-uefi` | Compilación cruzada | Pendiente de instalación (Fase 1) |
| QEMU + firmware OVMF/AAVMF | Ejecución x86_64/AArch64 | Pendiente de instalación (Fase 1) |
| `llvm-tools` (rustup component) | `objdump`/`nm` de binarios kernel | Con rustup |
| GitHub CLI (`gh`) | PRs, CI, releases | Pendiente de instalación |
| Graphify | Grafo del repo (análisis) | Disponible; salida en `graphify-out/` (gitignored) |

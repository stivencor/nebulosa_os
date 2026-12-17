# Arquitectura — Nebulosa OS

Estado: **propuesto** (detalle en ADRs 0001–0008). Este documento cambiará solo mediante ADR.

## 1. Visión en capas

```text
Aplicaciones (userspace) ── terminal, apps gráficas
Escritorio / Window manager / Compositor (userspace, sobre framebuffer)
Servicios del sistema (userspace) ── fs, red (futuro), sesión
IPC (paso de mensajes + memoria compartida) ── Fase 11
Syscalls (ABI estable y versionada)
─────────────────────────────────────────────────────────
Núcleo Nebulosa (Rust no_std)
  memoria │ procesos/hilos/scheduler │ interrupciones │ VFS
HAL (traits agnósticas) ◀── arch/x86_64 · arch/aarch64
Drivers (sobre HAL)
─────────────────────────────────────────────────────────
Firmware UEFI (OVMF/AAVMF) o BIOS legacy · Bootloader
Hardware / QEMU (q35 x86_64 · virt AArch64)
```

Modelo: **núcleo monolítico modular** (memoria, scheduler, VFS dentro del núcleo) con **servicios y pila gráfica en userspace** comunicados por IPC. Decisión y alternativas: ADR-0003.

## 2. Mapa de crates (workspace, Fase 1+)

| Crate/ruta | Responsabilidad | Depende de |
|---|---|---|
| `boot/` | Glue de arranque por arquitectura: consumir BootInfo/memmap UEFI, GOP, saltar al núcleo | `hal`, crate de arquitectura |
| `architectures/x86_64` | GDT/IDT, paginación x86_64, APIC/PIC, serial COM | `hal` (impl) |
| `architectures/aarch64` | TTBR/EL1, GICv2/GICv3, PL011 UART, timer | `hal` (impl) |
| `hal/` | Traits: `Arch`, memoria física/virtual, interrupciones, timer, framebuffer, bloque | — (agnóstico) |
| `memory/` | Frame allocator, paginación, heap del núcleo, address spaces | `hal` |
| `kernel/` | Init, panic handler, syscalls, IPC local | resto del núcleo |
| `process/` | Threads (Fase 6), procesos, scheduler preemptivo | `memory`, `hal` |
| `drivers/` | Serial, teclado PS/2/PL050, ATA/NVMe (Fase 9), framebuffer | `hal` |
| `filesystem/` | VFS + ramfs primero; impl en disco después (ADR-0006) | `drivers` (bloque) |
| `services/` | Servicios userspace | IPC |
| `graphics/` | Framebuffer userspace, blitter 2D software | IPC/framebuffer |
| `compositor/`, `desktop/`, `applications/` | Pila gráfica y apps | `graphics` |
| `libraries/` | Libc mínima propia / runtime de aplicaciones | syscalls |
| `tools/` | Utilidades host (mkimg, scripts QEMU) — `std` permitido | host |
| `tests/` | Tests de integración QEMU (harness por serie) | imágenes boot |

Prohibido: dependencias circulares entre crates del núcleo; `arch/*` no importa drivers; los drivers no tocan registros directamente (solo vía HAL).

## 3. Arranque (ADR-0002)

- **x86_64:** spike con crate `bootloader` (rust-osdev: BIOS+UEFI, `BootInfo` con mapa de memoria y framebuffer) y comparativa contra bootloader UEFI propio con `uefi-rs` y contra protocolo **Limine**.
- **AArch64:** aplicación EFI con `uefi-rs` (`GraphicsOutput`, `memory_map`, `exit_boot_services`) como bootloader propio, o Limine si la comparativa lo favorece.
- Contrato de salida del bootloader (agnóstico): mapa de memoria física, framebuffer GOP (base, stride, formato), ACPI (x86_64) / DTB (AArch64), RSDP/ramdisk inicial si existe. Formalizar como `BootInfo` propio en `hal` para no acoplar el kernel a un proveedor.

## 4. Memoria (ADR-0004)

Frame allocator bitmap desde el mapa de arranque; paginación 4 KiB (base) con páginas grandes donde aplique; heap del núcleo con allocator tras trait; aislamiento por address space (CR3/TTBR0 por proceso); guard pages en stacks del núcleo. DMA/IOMMU: fase posterior, documentado en seguridad.

## 5. Procesos, hilos e IPC (ADR-0005)

Fase 6: hilos del núcleo + primer proceso userspace; scheduler round-robin preemptivo por timer. Fase 11: IPC por paso de mensajes (endpoints, capacidades) + memoria compartida explícita. La ABI de syscalls se versiona desde su primera definición.

## 6. Almacenamiento (ADR-0006)

Trait `BlockDevice`; ramfs en memoria primero (sin disco); FAT32 en lectura sobre imagen de disco después; journaling fuera del alcance v1. Toda imagen de disco es entrada no confiable (fuzzing en testing).

## 7. Gráficos (ADR-0007)

Framebuffer GOP entregado por el bootloader; blitter 2D software propio; compositor y WM en userspace (Fases 13–15); sin aceleración GPU en v1. La entrada (teclado/ratón) entra por drivers → eventos IPC.

## 8. Seguridad (resumen)

Detalle en `docs/security/SECURITY_STRATEGY.md`. Invariantes: ring/EL separados, W^X, ASLR del núcleo cuando el bootloader lo permita, IPC con capacidades, `unsafe` auditado, imágenes de disco no confiables.

## 9. Targets Rust (a verificar en Fase 1)

Kernel: `x86_64-unknown-none`, `aarch64-unknown-none`. Bootloader EFI: `x86_64-unknown-uefi`, `aarch64-unknown-uefi`. Herramientas host: target del host. La fijación de toolchain se hace con `rust-toolchain.toml` (ADR-0008); hasta su instalación **no** se afirma compatibilidad de versiones de crates.

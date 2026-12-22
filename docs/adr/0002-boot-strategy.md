# ADR-0002: Estrategia de arranque x86_64/AArch64

**Fecha**: 2026-12-17
**Estado**: aceptado (spike ejecutable completado; evidencia abajo)
**Decisores**: Arquitecto del sistema, Hardware Engineer, Rust Kernel Engineer

## Contexto

El kernel necesita, por arquitectura: mapa de memoria física, framebuffer, HHDM y traspaso de control. Se compararon las vías con evidencia ejecutable en el spike NBL-9 (commits `4cb9ec7` y el spike Limine en `feature/NBL-9-limine-spike`), ambas arrancando en QEMU 11.1.0 con OVMF `edk2-stable202611-r1`.

## Decisión

**Adoptamos el boot protocol Limine (12.x) como vía de arranque del producto, para x86_64 y AArch64.** El kernel consume un `BootInfo` propio (`hal::boot`, aterrizado con NBL-4: tests host 5/5 + boot QEMU verificado) traducido desde las respuestas del protocolo en el glue de arranque, nunca los tipos del crate directamente. La variante `boot-bootloader` (crate rust-osdev) **fue eliminada** al aterrizar NBL-4, como estaba previsto; su evidencia vive en el historial de git (PR #2) y en la tabla inferior.

## Evidencia del spike (2026-12-17)

| Criterio | (a) crate `bootloader` 0.11 | (b) Limine 12.12 | (c) bootloader UEFI propio (uefi-rs) |
|---|---|---|---|
| Boot UEFI x86_64 | ✔ `BOOT SPIKE OK` (banner, framebuffer presente, 107 regiones memoria) | ✔ `LIMINE SPIKE OK` (base rev 6, HHDM `0xffff800000000000`, fb 1280×800×32) | No probado (coste estimado: semanas) |
| AArch64 | ✘ solo x86_64 | ✔ `BOOTAA64.EFI` incluido en los binarios | ✔ posible (trabajo propio por arch) |
| Integración kernel | `bootloader_api` (mínimo esfuerzo) | crate `limine` 0.6 + linker script higher-half propio (más control, menos magia) | todo propio |
| Build system | interno complejo: **falló con rutas de usuario con espacios** en windows-gnu (evidencia en ADR-0008) | binarios precompilados + ISO estándar (xorriso vía Docker) | propio |
| Madurez/mantenimiento | experimental, API cambiante | maduro, spec pública (base rev 6), multiboot | 100% propio (máximo mantenimiento) |
| BIOS + UEFI | ✔ ambos | ✔ ambos | propio |

Las tres vías exigen nightly para el producto (Fase 4 necesita `abi_x86_interrupt`; además `limine` 0.6 usa `ptr_metadata`).

## Alternativas consideradas

### (a) crate `bootloader` (rust-osdev) — como vía única
- **Ventajas**: integración mínima; ya funcionando.
- **Inconvenientes**: sin AArch64; build system interno frágil en Windows; experimental.
- **Por qué no**: obliga a mantener dos vías de arranque (x86_64 y AArch64) en vez de una.

### (c) Bootloader UEFI propio con uefi-rs — desde el día uno
- **Ventajas**: control total, cero dependencias de boot.
- **Inconvenientes**: reescribir GOP, memory map, ELF loader y page tables handoff por arquitectura antes de tener núcleo.
- **Por qué no**: duplica gratis lo que Limine da probado; se reevalúa en fases posteriores si hay necesidades que Limine no cubra (se documentaría en ADR nuevo).

## Consecuencias

### Positivas
- Una sola vía de arranque para x86_64 y AArch64 (misma disciplina de pruebas).
- Desacoplamiento limpio: el kernel solo conoce `hal::BootInfo` (NBL-4).
- Herramienta de imagen simple y reproducible (`tools/boot` bin `mkiso`; xorriso vía Docker coincide con CI).

### Negativas
- Linker script higher-half propio (ya escrito y probado: `kernel/linker.ld`).
- Dependencia del proyecto Limine (vigilada en `project/DEPENDENCIES.md`).

### Riesgos
- El crate `limine` 0.6 es un fork reciente de la interfaz Rust (repo `limine-boot-rust`, MIT/Apache) → mitigación: son 891 líneas; si se abandona, el protocolo se implementa a mano (es una spec pública, no una caja negra).
- El setup QEMU del spike es UEFI-first; BIOS legacy se probará al definir los artifacts de instalación (Fase 18).

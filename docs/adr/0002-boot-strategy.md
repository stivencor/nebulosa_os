# ADR-0002: Estrategia de arranque x86_64/AArch64 (spike comparativo)

**Fecha**: 2026-12-17
**Estado**: propuesto
**Decisores**: Arquitecto del sistema, Hardware Engineer

## Contexto

El núcleo necesita, por arquitectura: mapa de memoria física, framebuffer (GOP), y traspaso de control tras `ExitBootServices` (UEFI) o equivalente BIOS. Investigado con Context7: el crate `bootloader` (rust-osdev) soporta BIOS/UEFI en x86_64 entregando `BootInfo`; `uefi-rs` ofrece GOP, `memory_map` y `exit_boot_services` para aplicaciones EFI. Limine soporta un protocolo multarquitectura (x86_64/AArch64) pero aún no se ha verificado su documentación en esta auditoría.

## Decisión

Ejecutamos un **spike en Fase 2** comparando tres vías contra criterios de salida únicos: (a) `bootloader` crate en x86_64 + app EFI `uefi-rs` propia en AArch64; (b) Limine en ambas; (c) bootloader UEFI propio con `uefi-rs` en ambas. Criterios: boot por serie en QEMU (`q35` y `virt`) con firmware OVMF/AAVMF, `BootInfo` equivalente (memoria + GOP), tamaño/complejidad, licencia y mantenimiento. El kernel consume un **`BootInfo` propio definido en `hal`**, nunca el tipo del proveedor, para poder cambiar de bootloader sin tocar el núcleo. La elección se acepta/cierra este ADR con la evidencia del spike.

## Alternativas consideradas

### Alternativa 1: Solo BIOS legacy x86_64
- **Por qué no**: AArch64 no tiene BIOS; UEFI es el camino común y el presente.

### Alternativa 2: Bootloader 100% propio desde el día uno en ambas arquitecturas
- **Ventajas**: control total, sin dependencia experimental.
- **Inconvenientes**: retrasa el primer arranque (Fase 2) semanas.
- **Por qué no**: se reevalúa tras el spike si (a)/(b) fallan los criterios.

## Consecuencias

### Positivas
- Primer arranque temprano en x86_64; desacoplamiento del proveedor.
- Decisión basada en evidencia ejecutable, no en preferencias.

### Riesgos
- API experimental de `bootloader` cambiante → mitigación: `BootInfo` propio + pin de versión exacta.
- Limine sin verificar → mitigación: verificar docs oficiales antes del spike; si no cumple licencias/mantenimiento, se descarta registrado.

# ADR-0004: Gestión de memoria: frames, paginación, heap y address spaces

**Fecha**: 2026-12-17
**Estado**: propuesto
**Decisores**: Arquitecto del sistema, Rust Kernel Engineer

## Contexto

El mapa de memoria usable viene del bootloader (UEFI/boot info). Hay que asignar frames físicos, paginar por arquitectura (x86_64 4 niveles; AArch64 TTBR con granpages), proveer heap al núcleo sin `std`, y aislar address spaces por proceso desde que exista userspace (Fase 6).

## Decisión

- **Frame allocator bitmap** construido desde el mapa de arranque (regiones `USABLE`/`CONVENTIONAL`); el resto se marca reservado y nunca se entrega.
- **Paginación propia sobre `hal`**: cada arquitectura implementa crear address space, mapear (flags W^X por defecto) y cambiar de espacio (CR3 / TTBR0+ASID).
- **Heap del núcleo** con allocator tras trait en `memory`; la implementación concreta (propia mínima vs crate tipo linked-list) se decide al implementar Fase 5 con benchmark y auditoría de `unsafe` — no se adopta crate sin ese análisis (`DEPENDENCIES.md`).
- **Guard pages** en stacks del núcleo y strings de strings sensibles; todo acceso userspace se valida en la frontera de syscall.

## Alternativas consideradas

### Alternativa 1: Buddy allocator de frames desde el inicio
- **Ventajas**: asignación contigua eficiente.
- **Inconvenientes**: complejidad y superficie de bugs innecesarias en v1.
- **Por qué no**: bitmap basta para QEMU/hardware típico v1; buddy es optimización posterior con ADR propio.

### Alternativa 2: Mapear todo el físico siempre (identity completo permanente)
- **Por qué no**: rompe el aislamiento por proceso y la política W^X.

## Consecuencias

### Positivas
- Determinista y testeable en host con mapas sintéticos (TDD real en Fase 5).
- Aislamiento listo para Fase 6 sin rediseño.

### Negativas
- Bitmap: búsqueda lineal de primer frame libre; aceptable en v1, medible después.

### Riesgos
- Errores en tablas de páginas corrupten el núcleo en silencio → mitigación: tests de aislamiento en QEMU (Fase 5) con guard page que debe fallar.

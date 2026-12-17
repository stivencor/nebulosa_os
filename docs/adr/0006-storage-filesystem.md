# ADR-0006: Almacenamiento y filesystem (ramfs → FAT32)

**Fecha**: 2026-12-17
**Estado**: propuesto
**Decisores**: Storage Engineer, Security Engineer

## Contexto

Fase 10 necesita persistencia sin asumir todavía un formato en disco complejo. Las imágenes de disco deben tratarse como entrada no confiable (decisión de seguridad).

## Decisión

- Trait **`BlockDevice`** en `hal` (lectura/escritura por bloques, tamaño de bloque variable); drivers ATA/NVMe/etc. lo implementan detrás del HAL.
- **VFS propio** con ramfs en memoria primero (sin disco): valida VFS, permisos y rutas sin riesgo de imagen hostil.
- **FAT32 en lectura** (implementación propia pequeña, sin crate externa sin auditar) como primer formato en disco; escritura y journaling fuera de v1.
- Todo parser de estructuras en disco: validación de límites antes de cada acceso, **cero `unwrap`**, fuzzing host obligatorio antes de dar la fase por cerrada.

## Alternativas consideradas

### Alternativa 1: ext2 desde el inicio
- **Por qué no**: complejidad (inodos, bloques indirectos) sin necesidad v1; FAT32 es legible por cualquier host para pruebas.

### Alternativa 2: Adoptar crate FS existente probada
- **Ventajas**: menos código propio.
- **Inconvenientes**: superficie `unsafe`/mantenimiento no auditada en `no_std` bare-metal.
- **Por qué no**: se reevalúa con auditoría en Fase 10 si el coste propio se dispara; registrar en `DEPENDENCIES.md`.

## Consecuencias

### Positivas
- Progresión por riesgo creciente: memoria → disco de solo lectura → (futuro) escritura.
- Interoperabilidad de imágenes con herramientas de host para testing.

### Negativas
- FAT32 sin journaling: corrupción posible ante corte de energía; documentado como limitación v1.

### Riesgos
- Bucle infinito/overflow con metadatos corruptos → fuzzing + límites duros en cada SECTOR leído.

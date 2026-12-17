# ADR-0003: Núcleo monolítico modular + servicios userspace; HAL por traits

**Fecha**: 2026-12-17
**Estado**: propuesto
**Decisores**: Arquitecto del sistema, Security Engineer

## Contexto

Hay que elegir dónde viven memoria, scheduler, VFS, drivers y servicios. Un microkernel puro maximiza aislamiento pero exige IPC Maduro desde el día uno; un monolito total simplifica el arranque pero mezcla privilegios.

## Decisión

Usamos un **núcleo monolítico modular**: memoria, procesos/scheduler, VFS e IPC mínimo residen en el núcleo. **Servicios** (FS en disco), **pila gráfica completa** (compositor, WM, escritorio) y aplicaciones viven en **userspace** y se comunican por IPC (Fase 11). Todo acceso a hardware pasa por **traits HAL agnósticas** implementadas en `architectures/x86_64` y `architectures/aarch64`; fuera de `arch/*` no se toca ningún registro.

## Alternativas consideradas

### Alternativa 1: Microkernel puro (todo en userspace, drivers incluidos)
- **Ventajas**: aislamiento máximo.
- **Inconvenientes**: IPC y drivers userspace antes del primer arranque útil; complejidad prematura.
- **Por qué no**: se puede migrar servicio a servicio después; empezar puro retrasa Fases 3–6.

### Alternativa 2: Monolito total (desktop dentro del núcleo)
- **Por qué no**: superficie de fallo enorme; cualquier bug gráfico = panic del kernel.

## Consecuencias

### Positivas
- Arranque simple; aislamiento donde más importa (gráficos/apps); HAL testeable por contrato.

### Negativas
- La ABI de syscalls/IPC se vuelve crítica: versionarla desde v1 (Fase 11).
- Drivers en núcleo hasta Fase 9 implican revisión de seguridad estricta.

### Riesgos
- Filtraciones de abstracción por arquitectura → mitigación: traits en `hal` revisadas contra ambas arquitecturas antes de aceptar drivers.

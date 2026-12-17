# ADR-0005: Procesos, hilos, scheduler e IPC

**Fecha**: 2026-12-17
**Estado**: propuesto
**Decisores**: Arquitecto del sistema, Rust Kernel Engineer

## Contexto

Fases 6 y 11 necesitan: threads del núcleo, procesos userspace aislados, multitarea preemptiva fiable por timer, y comunicación entre servicios sin compartir memoria por defecto.

## Decisión

- **Hilos del núcleo primero** (Fase 6), con stacks propios y guard pages; **procesos** = address space + hilos, creados al entrar userspace.
- **Scheduler round-robin preemptivo** por ticks de timer, con colas por prioridad simples (sin herencia de prioridad hasta que exista un caso medible).
- **IPC por paso de mensajes con endpoints/capacidades**: un proceso solo puede hablar con endpoints cuya capacidad posee; memoria compartida solo como mapeo explícito bilateral y revocable. La ABI de syscalls se versiona (`ABI v1`) y todo cambio incompatible exige bump de versión.

## Alternativas consideradas

### Alternativa 1: Scheduler cooperativo
- **Por qué no**: un hilo bloqueado congela el sistema; la multitarea exigida es preemptiva.

### Alternativa 2: Memoria compartida como mecanismo IPC primario
- **Por qué no**: races y fuga de privilegios por defecto; queda como optimización explícita.

## Consecuencias

### Positivas
- Seguridad por construcción en la frontera entre servicios.
- ABI estable preparada para aplicaciones y para migrar servicios a userspace.

### Negativas
- El paso de mensajes por el núcleo cuesta rendimiento; se medirá en Fase 17.

### Riesgos
- Deadlocks por orden de capacidades → mitigación: pruebas de cliente/servicio en Fase 11 con timeouts y escenarios de denegación.

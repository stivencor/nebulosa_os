# Nebulosa OS

Sistema operativo independiente desarrollado desde cero en Rust (`no_std`), para **x86_64** y **AArch64**. Sin usar Linux, Windows, BSD ni ningún otro kernel como base.

> **Estado actual: Fase 0 (auditoría y planificación) — sin código de kernel todavía.**
> El toolchain de desarrollo aún no está instalado en el entorno (Rust/QEMU/GitHub CLI ausentes del `PATH`); ver `project/MASTER_PLAN.md` §3 para la evidencia y los bloqueos.

## Visión

Un sistema operativo modular, seguro y mantenible: núcleo propio con gestión de memoria, procesos multitarea, HAL por arquitectura, drivers, sistema de ficheros, servicios e IPC, y una pila gráfica completa (framebuffer → compositor → window manager → escritorio → aplicaciones).

Fases del proyecto (Fase 0 → Fase 18): ver [`project/ROADMAP.md`](project/ROADMAP.md).
Arquitectura: [`project/ARCHITECTURE.md`](project/ARCHITECTURE.md).
Decisiones (ADR): [`docs/adr/`](docs/adr/).

## Estructura prevista

```text
boot/            cargadores y glue de arranque por arquitectura
kernel/          núcleo (init, syscalls, IPC)
hal/             traits de abstracción de hardware
architectures/   x86_64/  aarch64/
memory/ process/ drivers/ filesystem/ services/ security/
graphics/ compositor/ desktop/ applications/
libraries/ tools/ tests/
docs/  project/
```

Adaptación según ADR-0008 (toolchain) y al workspace de Fase 1.

## Requisitos de desarrollo (pendientes de instalación)

- Rustup con targets `x86_64-unknown-none`, `aarch64-unknown-none`, `x86_64-unknown-uefi`, `aarch64-unknown-uefi`.
- QEMU (`qemu-system-x86_64`, `qemu-system-aarch64`) con firmware OVMF (x86_64) y AAVMF (AArch64).
- GitHub CLI (`gh`) para PRs/CI/releases.

Comandos exactos se fijarán en Fase 1 y se documentarán en `docs/development/BUILD.md`. Hasta entonces, **no afirmar que el proyecto compila**.

## Gestión del proyecto

- **Jira**: fuente de verdad de tareas (proyecto Nebulosa OS; creación pendiente — ver `project/MASTER_PLAN.md`).
- **GitHub**: fuente de verdad del código y las releases.

## Documentación

| Documento | Contenido |
|---|---|
| [`project/MASTER_PLAN.md`](project/MASTER_PLAN.md) | Plan maestro, auditoría Fase 0, organización Jira/GitHub propuesta |
| [`project/ARCHITECTURE.md`](project/ARCHITECTURE.md) | Arquitectura del sistema y contratos entre capas |
| [`project/ROADMAP.md`](project/ROADMAP.md) | Fases 0–18, dependencias, criterios de aceptación |
| [`project/DEPENDENCIES.md`](project/DEPENDENCIES.md) | Política y candidatas de dependencias externas |
| [`project/RISKS.md`](project/RISKS.md) | Registro de riesgos |
| [`project/RELEASE_POLICY.md`](project/RELEASE_POLICY.md) | Versionado y puerta de release |
| [`docs/testing/TESTING_STRATEGY.md`](docs/testing/TESTING_STRATEGY.md) | Estrategia de pruebas por arquitectura |
| [`docs/security/SECURITY_STRATEGY.md`](docs/security/SECURITY_STRATEGY.md) | Modelo de amenazas y políticas de seguridad |
| [`docs/adr/`](docs/adr/) | Registros de decisiones de arquitectura |

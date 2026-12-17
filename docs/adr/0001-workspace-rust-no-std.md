# ADR-0001: Workspace Rust `no_std` propio y modular

**Fecha**: 2026-12-17
**Estado**: propuesto
**Decisores**: Arquitecto del sistema

## Contexto

Nebulosa OS se desarrolla desde cero en Rust para x86_64 y AArch64, sin base en otro kernel. Se necesita una estructura que compile para targets sin `std`, permita tests en host de la lógica pura y fije fronteras entre subsistemas desde el día uno.

## Decisión

Usamos un **workspace Cargo monorepo** con crates por subsistema (`kernel`, `hal`, `architectures/*`, `memory`, `process`, `drivers`, `filesystem`, `services`, `graphics`, `compositor`, `desktop`, `applications`, `libraries`, `tools`, `tests`). Todo el código del SO es `#![no_std]`; `std` solo se permite en `tools/` (host). La edición y versiones de toolchain se fijan en Fase 1 vía `rust-toolchain.toml` (ADR-0008) — no se fijan ahora porque el entorno aún no tiene Rust instalado.

## Alternativas consideradas

### Alternativa 1: Un único crate monolítico
- **Ventajas**: simple al principio.
- **Inconvenientes**: sin fronteras compilables; tests host difíciles; acoplamiento total.
- **Por qué no**: contradice la modularidad exigida y la estrategia de testing.

### Alternativa 2: Repositorios separados por crate
- **Ventajas**: publicación independiente.
- **Inconvenientes**: versionado cruzado, CI múltiple, fricción extrema para un SO.
- **Por qué no**: coste operativo injustificado en v1.

## Consecuencias

### Positivas
- Fronteras verificables por el compilador; lógica pura testeable en host.
- Commits atómicos multi-crate en un solo repo/PR.

### Negativas
- El workspace crece; hay que vigilar dependencias circulares (prohibidas por `AGENTS.md`).

### Riesgos
- Sobre-ingeniería de crates vacías → mitigación: crear cada crate solo con su primera tarea real.

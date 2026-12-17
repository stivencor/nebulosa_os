# Estrategia de testing — Nebulosa OS

## Principio

TDD donde la lógica es testeable en host; verificación QEMU determinista para arranque/hardware. **Nunca** se afirma un nivel de evidencia superior al ejecutado (`AGENTS.md`).

## Pirámide

| Nivel | Qué | Dónde | Cuándo |
|---|---|---|---|
| Unitarios host | Lógica pura: allocators (mock de memoria), parsers FS, scheduler lógico, protocolos | `cargo test` en target host | Siempre (TDD) |
| Unitarios en target | Código que solo corre en `no_std` | Harness QEMU por serie | Fases 3+ |
| Integración boot | Smoke test: arranque → log esperado → exit code de QEMU | Scripts `tools/` + CI | Cada PR que toque boot/núcleo |
| Integración sistema | FS sobre imagen, IPC, procesos | QEMU x86_64 `q35` y AArch64 `virt` | Fases 10–16 |
| Fuzz | Parsers de FS y de protocolos de arranque | `cargo fuzz` en host (Fase 10) | Antes de release |
| Regresión | Suite completa por arquitectura | CI | Merge a `develop`/`main` |

## Harness QEMU (determinista)

- Salida por serie asertada por substring + código de salida de QEMU (`-device isa-debug-exit` en x86_64; equivalente PMM en AArch64 o timeout con log).
- Firmware: OVMF (x86_64) y AAVMF (AArch64) fijados por versión en `tools/qemu/` (descarga pinneada o dependencia del runner de CI).
- Sin sleeps frágiles: esperar patrones de log con timeout.

## CI (GitHub Actions, a crear en Fase 1)

Matriz: `cargo fmt --check`, `cargo clippy -- -D warnings`, tests host, `cargo check` en `x86_64-unknown-none` y `aarch64-unknown-none`, smoke QEMU x86_64; AArch64 QEMU en cuanto exista imagen. `cargo audit` semanal.

## Cobertura

Objetivo: ≥80% en lógica pura testeable en host (Crates de `memory` lógico, `filesystem` parsers, `process` scheduler). El código `arch/*` se cubre con smoke/integración QEMU, no con porcentaje.

## Definición de Done (testing)

Test que falla antes y pasa después (o evidencia equivalente documentada en Jira para boot/hardware), ejecutado y con salida registrada en el PR.

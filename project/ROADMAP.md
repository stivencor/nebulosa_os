# Roadmap — Nebulosa OS (Fases 0–18)

Cada fase = 1 épica Jira propuesta. Una fase solo se da por cerrada con su criterio de aceptación verificado (evidencia en Jira + PR). "Compila" ≠ "funciona": ver niveles de evidencia en `AGENTS.md`.

| Fase | Épica | Entregables clave | Criterio de aceptación (verificable) | Verificación |
|---|---|---|---|---|
| 0 | Fundación y planificación | Esta estructura de docs, ADRs, auditoría | Docs en `main`; bloqueos documentados | Revisión + push a GitHub |
| 1 | Infraestructura de desarrollo | Toolchain fijado, workspace, CI, QEMU local | `cargo check` en 2 targets `--target *-unknown-none` en CI | CI verde |
| 2 | Bootloader y primer arranque | Spike ADR-0002, imagen bootable x86_64; AArch64 según decisión | QEMU imprime por serie identificador del kernel en ambas arquitecturas objetivo de la fase | Harness QEMU |
| 3 | Núcleo mínimo | Init, memoria boot, panic handler, log por serie | Boot sin panic; log ordenado; tests host de módulos puros | QEMU + `cargo test` host |
| 4 | Interrupciones y excepciones | IDT/vector table, timer, teclado básico | Timer genera ticks; excepción controlada se registra (no cuelgue silencioso) | QEMU interactivo/script |
| 5 | Memoria | Frame allocator, paginación, heap, address spaces | Tests: alloc/free, aislamiento entre espacios, guard page fault | Tests en QEMU/host |
| 6 | Procesos y multitarea | Hilos, scheduler preemptivo, primer proceso userspace | Dos hilos/procesos avanzan; cambio de contexto sin corrupción | QEMU |
| 7 | Soporte x86_64 completo | GDT/IDT/APIC, serial, framebuffer GOP | Suite smoke x86_64 verde en QEMU q35 | CI QEMU x86_64 |
| 8 | Soporte AArch64 completo | EL1, GIC, PL011, timer, GOP | Suite smoke AArch64 verde en QEMU virt | CI QEMU aarch64 |
| 9 | HAL y drivers | Traits HAL estables, drivers serial/teclado/ata-nvme según hardware QEMU | Drivers con tests; sin acceso directo a registros fuera de `arch/*` | Revisión + QEMU |
| 10 | Filesystem y almacenamiento | VFS, ramfs, FAT32 lectura, persistencia básica | Leer/escribir ficheros en imagen; fuzz de parser sin panic | QEMU + fuzz host |
| 11 | Servicios e IPC | Syscalls v1, endpoints, servicio de fs userspace | Cliente/servicio intercambian mensajes; permisos deniegan acceso indebido | QEMU |
| 12 | Seguridad y aislamiento | W^X, capacidades IPC, auditoría `unsafe`, hardening | Checklist de `SECURITY_STRATEGY` verde; revisión de seguridad firmada | Auditoría |
| 13 | Subsistema gráfico | Framebuffer userspace, fuentes bitmap, blitter 2D | Texto y primitivas 2D en pantalla QEMU | QEMU gráfico |
| 14 | Compositor y window manager | Buffers por ventana, foco, arrastre básico | Dos ventanas visibles e interactivas | QEMU gráfico |
| 15 | Escritorio | Shell gráfica, lanzador, terminal | Escritorio usable con teclado/ratón emulados | QEMU gráfico |
| 16 | Aplicaciones | Terminal, editor básico, ejemplos | Apps ejecutan como procesos aislados | QEMU |
| 17 | Integración y optimización | End-to-end, rendimiento básico, regresión completa | Suite completa verde en ambas arquitecturas | CI |
| 18 | Instalación y distribución | Imagen instalable, instalador documentado, release 1.0.0 | Instalación limpia en QEMU desde imagen; release publicado según `RELEASE_POLICY` | Checklist release |

## Dependencias entre fases

```text
0 → 1 → 2 → 3 → 4 → 5 → 6 → 7 ∥ 8 → 9 → 10 → 11 → 12 → 13 → 14 → 15 → 16 → 17 → 18
```
(7 y 8 en paralelo tras la 6; 9 consolida ambas.)

## Sprint 1 (inmediato tras Fase 0)

1. Instalar toolchain (rustup, QEMU, `gh`) — requiere autorización (§4 `MASTER_PLAN`).
2. Crear proyecto Jira Nebulosa OS + board; crear épicas Fases 1–3 y tareas de este sprint.
3. `rust-toolchain.toml`, workspace vacío, CI de formato/clippy/build cruzado.
4. Spike ADR-0002 (arranque x86_64 por serie en QEMU).
5. `docs/development/BUILD.md` con comandos exactos verificados.

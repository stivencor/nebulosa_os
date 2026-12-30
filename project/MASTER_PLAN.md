# Plan maestro — Nebulosa OS

**Fecha:** 2026-12-30 - **Fase actual:** 18 (Instalacion y distribucion; release 0.9.0-rc.2 publicado - corrige las ISO de rc.1, que no incluian stage 3 de Limine; 1.0.0 estable pendiente de hardware real o excepcion aprobada segun RELEASE_POLICY)
**Orquestación:** OpenCode (ECC como metodología) · **PM:** Jira · **Código:** GitHub

## 1. Misión y alcance

Construir un sistema operativo independiente, principalmente en Rust, para x86_64 y AArch64, con núcleo propio (sin base en otro SO), HAL, memoria, procesos multitarea, drivers, filesystem, IPC, seguridad, pila gráfica completa (compositor, window manager, escritorio), aplicaciones, terminal y mecanismos de instalación/distribución.

Fuera de alcance permanente: usar otro kernel como base; ejecutar el kernel sobre hardware del host sin virtualización; afirmar soporte sin evidencia (§7).

## 2. Principios

1. Evidencia antes que afirmaciones (niveles en `AGENTS.md`).
2. `no_std` y `unsafe` mínimo y auditado.
3. Una sola fuente de verdad por ámbito: Jira (tareas), GitHub (código), repo (docs/ADR).
4. Cambios pequeños, revisados y probados, integrados por PR.
5. Sin secretos en el repo; sin telemetría.

## 3. Auditoría Fase 0 (evidencia, 2026-12-17)

| Área | Hallazgo verificado | Acción |
|---|---|---|
| OpenCode | Desktop **v2.5.1** en ejecución; CLI en `AppData\Roaming\ai.opencode.desktop\cli\2.5.1-x64\opencode-cli.exe` (**no en `PATH`**) | Usar ruta completa o añadir a `PATH` (Fase 1) |
| Config OpenCode | `~/.config/opencode/opencode.json`: MCP `atlassian`, `browse`, `context7`, `playwright`, `rea`; plugins `ecc-universal`, `ponytail`, `opencode-unslop-plugin` | Sin cambios en Fase 0 |
| ECC | Instalado: **329 skills**, 19 agentes, 105 comandos en `~/.config/opencode/`; skills de Rust/Jira/GitHub/ADR verificadas y cargadas | Usar según tarea (§5) |
| MCP | `atlassian`, `browse`, `context7`, `playwright`, `rea` → **connected** (`opencode-cli mcp list`) | — |
| Git | `git 2.53.0.windows.3`; identidad `stivencor` configurada | OK |
| GitHub CLI | **Instalado (2026-12-17):** `gh 2.108.0` en `C:\Program Files\GitHub CLI` (sin `PATH` de sesión, sin login) | Autenticar vía `gh auth login` (acción del usuario, NBL-5) |
| GitHub repo | `stivencor/nebulosa_os` **existe y es privado** (API sin auth = 404; repo inexistente de control = error 128). Repo local inicializado y primer push verificado: commit `f62117a` en `main` y `develop` | OK (credenciales HTTPS almacenadas funcionan para push) |
| Jira | Sitio `jamescordoba.atlassian.net`, acceso **read-write**. **Proyecto Nebulosa OS creado por el usuario (2026-12-17): `NBL` — "Nebulosa_os", next-gen.** Épicas NBL-1/NBL-2 y 7 tareas del Sprint 1 creadas con dependencias y evidencia vía MCP. Tipos disponibles: Epic, Subtask, Tarea, Historia, Feature, Error | OK — gestionar tareas en Jira |
| Rust | **Instalado y verificado (2026-12-17):** `rustc 1.100.1`, rustup 1.29.3; targets `*-unknown-none`/`*-unknown-uefi` en x86_64 y AArch64. Fijado en `rust-toolchain.toml` | OK — Fase 1 en curso |
| QEMU | **Instalado y verificado (2026-12-17):** 11.1.0 vía winget; `qemu-system-x86_64` y `qemu-system-aarch64` responden `--version` | OK — firmware OVMF/AAVMF pendiente (NBL-8) |
| Host | Windows, `AMD64` | QEMU x86_64 nativo; AArch64 vía emulación |

**Conclusión:** la planificación puede aprobarse y versionarse ya; la compilación y el boot dependen de instalar el toolchain. No se ha instalado nada (política §13 del prompt maestro: autorización previa para software global).

## 4. Bloqueos y decisiones necesarias

1. **Jira:** crear el proyecto Nebulosa OS (clave corta propuesta: `NBL`) y su board desde la UI de Jira. Mientras tanto no se crean issues (sería contaminar `KAN`).
2. **Toolchain:** autorizar instalación de rustup, QEMU y GitHub CLI (usuario, sin admin si es posible vía winget/rustup-init).
3. ~~Verificar push a GitHub~~ — **Hecho:** push de `main` y `develop` (`f62117a`) correcto el 2026-12-17.

## 5. Equipo de agentes (mapeo a capacidades reales)

| Rol | Agente ECC/OpenCode disponible | Skills principales |
|---|---|---|
| System Architect | `code-architect` | architecture-decision-records, blueprint |
| Rust Kernel Engineer | (orquestador) | rust-patterns, rust-testing |
| Hardware Engineer | (orquestador) | rust-patterns |
| Storage Engineer | (orquestador) | rust-patterns, rust-testing |
| Graphics Engineer | (orquestador) | frontend-design (solo capa de escritorio web si aplica) |
| Security Engineer | `silent-failure-hunter`, revisor de seguridad ad hoc | security-review |
| QA Engineer | `pr-test-analyzer`, `code-explorer` | rust-testing, verification-loop |
| Documentation Engineer | `comment-analyzer` | documentation-lookup |
| Project Manager | (orquestador vía MCP Atlassian) | jira-integration |

Regla: un rol sin agente dedicado lo ejecuta el orquestador con la skill citada. No se crean agentes redundantes.

## 6. Organización Jira propuesta (a crear al existir el proyecto)

Jerarquía: **EPIC → Story/Task → Subtask**, usando los tipos que el proyecto realmente exponga.

Épicas = fases del roadmap (`project/ROADMAP.md`): Infraestructura de desarrollo, Arranque, Núcleo mínimo, Interrupciones, Memoria, Procesos, x86_64, AArch64, HAL/Drivers, Filesystem, Servicios/IPC, Seguridad, Gráficos, Compositor/WM, Escritorio, Aplicaciones, Integración, Instalación.

Etiquetas: `architecture, kernel, memory, cpu, hal, drivers, storage, security, graphics, desktop, testing, documentation, infrastructure`.

Cada issue: resumen, descripción, objetivo, contexto técnico, criterios de aceptación, prioridad, dependencias, componente, agente responsable, skills, pasos, plan de pruebas, riesgos y Definition of Done. Trazabilidad: clave Jira en rama, commits, PRs y este plan.

Estados: se mapearán a los reales del workflow (no se asumen literales BACKLOG/READY/…).

## 7. GitHub y releases (resumen)

Estrategia de ramas y puerta de release: `project/RELEASE_POLICY.md`. Ramas: `main` (estable protegida cuando exista protección), `develop`, `feature/<CLAVE>-…`. Commits Conventional Commits con clave Jira. Todo cambio entra por PR revisado con CI verde. Tags anotados `vX.Y.Z`; nunca mover tags publicados.

## 8. Calidad, seguridad y testing (resumen)

- Testing: `docs/testing/TESTING_STRATEGY.md` (host + QEMU por arquitectura, CI).
- Seguridad: `docs/security/SECURITY_STRATEGY.md` (modelo de amenazas, política `unsafe`).
- Riesgos: `project/RISKS.md`. Dependencias: `project/DEPENDENCIES.md`.

## 9. Primer sprint (tras desbloquear §4)

1. Instalar toolchain y fijar `rust-toolchain.toml` + targets (ADR-0008).
2. Workspace Cargo `no_std` vacío + `cargo check` en ambos targets `--target *-unknown-none`.
3. Imagen UEFI mínima en QEMU x86_64 que imprima por serie (spike ADR-0002).
4. CI: formato, clippy, tests de host, build cruzado.
5. Crear épicas/tareas de Fase 1–3 en Jira y rama `develop` protegida.

## 10. Estado verificado

Fase 0 (documentación y planificación) **completa en el repo** tras el commit inicial. Sin código de kernel: nivel de evidencia = **0 (solo documentación)**. Porcentaje de proyecto: no aplica hasta que exista backlog en Jira aprobado.

## 11. Estado actual (addendum 2026-12-26)

- **Fases cerradas (evidencia en Jira + PRs fusionados):** Fases 2-11. Fase 6 procesos y multitarea (NBL-24); Fase 7 x86_64 (NBL-29: LAPIC NBL-31, GOP NBL-32); Fase 8 aarch64 (NBL-30: PL011 NBL-33, ramfb NBL-34); Fase 9 HAL y drivers (NBL-35: teclado NBL-36, traits NBL-37, AHCI NBL-38); Fase 10 filesystem (NBL-39: VFS+ramfs NBL-40, FAT32 fuzz NBL-41); Fase 11 servicios e IPC (NBL-42: syscalls v1 NBL-43, endpoints NBL-44, fs sobre IPC NBL-45, multi-proceso cooperativo NBL-46).
- **Nivel de evidencia alcanzado: 4 — Boot en QEMU** en ambas arquitecturas (smoke suite verde en CI por PR). Hardware real: sin probar (niveles 5).
- **Hallazgos de plataforma documentados en ADRs:** ADR-0002 (Limine), ADR-0008 (toolchain/QEMU/CI), ADR-0009 (frames de excepción AArch64 autónomos; QEMU TCG fuerza M=EL1h).
- **Fase en curso:** Fase 18 - Instalacion y distribucion (imagen instalable, instalador documentado, release 1.0.0; epica por crear).
- **Nota:** las secciones 3-9 de este documento son el snapshot de Fase 0 (2026-12-17); el estado vivo vive en Jira (fuente de verdad de tareas) y el CHANGELOG.

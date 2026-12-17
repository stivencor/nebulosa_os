# AGENTS.md — Instrucciones del proyecto Nebulosa OS

Este archivo es la fuente de instrucciones para cualquier agente (humano o IA) que trabaje en este repositorio. Léelo antes de tocar código.

## Identidad del proyecto

- **Nebulosa OS**: sistema operativo independiente, desarrollado desde cero, principalmente en Rust `no_std`.
- **Arquitecturas objetivo**: `x86_64` y `AArch64` (ARM64).
- **Restricción dura**: prohibido usar Linux, Windows, BSD u otro kernel existente como base. Bootloaders, firmware UEFI y herramientas externas están permitidos si están justificados en un ADR.

## Fuentes de verdad

| Ámbito | Fuente |
|---|---|
| Tareas, épicas, estados | Jira (proyecto Nebulosa OS — ver estado en `project/MASTER_PLAN.md`) |
| Código, ramas, PRs, releases | GitHub: `https://github.com/stivencor/nebulosa_os.git` |
| Arquitectura y decisiones | Este repositorio: `project/` y `docs/adr/` |

No crear sistemas de tareas alternativos (ni locales ni en GitHub Issues) para trabajo oficial.

## Idioma

- Documentación del proyecto: **español**.
- Código, identificadores, mensajes de commit y nombres de rama: **inglés**.

## Flujo obligatorio por tarea

1. Leer la tarea de Jira y verificar dependencias y criterios de aceptación.
2. Rama: `feature/<CLAVE-JIRA>-descripcion` (o `fix/`, `refactor/`).
3. Implementar el cambio mínimo completo (incluidos llamadores, tests y fixtures afectados).
4. Compilar y probar; TDD cuando la lógica sea testeable en host.
5. Revisión de código; revisión de seguridad si toca memoria, privilegios, IPC, FS o drivers.
6. PR con: clave Jira, objetivo, módulos afectados, compatibilidad por arquitectura, tests ejecutados y resultados, riesgos, limitaciones conocidas.
7. Actualizar Jira con evidencia (comandos y resultados), nunca marcar DONE sin criterios verificados.

## Commits

Conventional Commits en inglés, con clave Jira cuando exista proyecto:

```text
<CLAVE> feat(memory): implement physical frame allocator
```

## Reglas de código (kernel)

- `no_std` en todo el kernel; prohibido `std` fuera de herramientas de host.
- `unsafe` solo donde exista invariante documentado con comentario `# Safety`. En crates no-arquitectura, `unsafe` requiere revisión del Security Engineer.
- Sin `unwrap()`/`expect()` en rutas del kernel salvo invariantes imposibles documentados; propagar errores tipados.
- Superficie `pub` mínima; preferir `pub(crate)`.
- Nada de secretos en el código; nada de telemetría telefónica a casa.

## Niveles de evidencia (no afirmar más de lo demostrado)

1. **Implementado** — código escrito.
2. **Compilado** — `cargo check/build` para el target.
3. **Testeado unitario** — tests en host o en QEMU.
4. **Boot en QEMU** — arranca y pasa smoke test por arquitectura.
5. **Hardware real** — probado en equipo físico (documentar modelo).

Una compilación cruzada **no** demuestra soporte funcional. Documentar siempre el nivel alcanzado.

## Ejecución segura

- El kernel solo se ejecuta en QEMU o máquinas virtuales aisladas. Nunca directamente sobre el host del desarrollador.
- No instalar software global, cambiar particiones ni modificar Jira/GitHub settings sin autorización explícita.
- Cambios destructivos (borrados, fuerza-push, reescritura de tags publicados): autorización previa.

## Documentación mínima por cambio

- ADR nuevo si hay decisión arquitectónica (ver `docs/adr/template.md`).
- Actualizar `CHANGELOG.md` en `[Unreleased]` para cambios de comportamiento.
- Actualizar la doc afectada (`project/` o `docs/...`) en el mismo PR.

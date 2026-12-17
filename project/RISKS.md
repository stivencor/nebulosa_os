# Registro de riesgos — Nebulosa OS

| # | Riesgo | Prob. | Impacto | Mitigación / contingencia |
|---|---|---|---|---|
| R1 | Toolchain ausente en el entorno (sin Rust/QEMU/`gh`) | Alta (confirmado) | Alto: bloquea compilación y CI local | Instalar con autorización (Fase 1); CI en GitHub Actions como red de seguridad; documentar comandos exactos |
| R2 | Proyecto Jira inexistente y MCP sin operación de creación | Alta (confirmado) | Medio: trazabilidad bloqueada | Crear proyecto+board en UI de Jira; alternativa temporal aprobada por el usuario (componente en `KAN`) solo si se autoriza |
| R3 | Alcance simultáneo x86_64 + AArch64 duplica HAL/drivers | Alta | Alto: velocidad y defectos | HAL por traits desde Fase 1; QEMU `virt`/`q35` como referencias únicas v1; hardware real fuera de v1 |
| R4 | Bootloader externo experimental (`bootloader` crate) cambia API | Media | Medio | `BootInfo` propio en `hal` desacopla el kernel; spike comparativo ADR-0002 (Limine/uefi-rs) |
| R5 | `unsafe` mal acotado en código de bajo nivel | Media | Alto: seguridad/estabilidad | Política `unsafe` con `# Safety`, lints `deny(unsafe_code)` fuera de `arch/*`, revisión de seguridad obligatoria |
| R6 | Imágenes de disco maliciosas/corruptas explotan el FS | Media | Alto | Parser FS como no confiable: fuzzing desde Fase 10, sin `unwrap`, límites verificados |
| R7 | Deriva de alcance (escritorio antes que núcleo sólido) | Media | Alto | Roadmap por fases con criterios; ninguna fase gráfica antes de Fase 12 |
| R8 | Dependencias abandonadas o yanked | Baja | Medio | Política en `DEPENDENCIES.md`: auditoría CI, mínimo de crates, código propio preferente |
| R9 | Pérdida de contexto entre sesiones/agentes | Media | Medio | Estado en Jira + docs del repo; `AGENTS.md` obligatorio; nada crítico solo en chat |
| R10 | Afirmar soporte no demostrado (daño reputacional) | Media | Medio | Niveles de evidencia en `AGENTS.md`; release policy exige evidencia por arquitectura |

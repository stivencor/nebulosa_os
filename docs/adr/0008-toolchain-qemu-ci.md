# ADR-0008: Toolchain fijado, QEMU y CI por arquitectura

**Fecha**: 2026-12-17
**Estado**: propuesto
**Decisores**: Arquitecto del sistema, QA Engineer

## Contexto

La auditoría Fase 0 confirma: **sin Rust, sin QEMU y sin `gh` instalados** en el host de desarrollo (solo `winget` disponible). Hay que fijar cómo se instala, qué versiones, y cómo se prueba sin hardware real en v1. No se fijan números de versión hasta tener el toolchain instalado y verificado (nada de inventar versiones en docs).

## Decisión

- **Instalación por el usuario** (requiere su autorización por ser software global): rustup (usuario, sin admin), QEMU y GitHub CLI vía `winget` cuando aplique.
- **`rust-toolchain.toml`** en la raíz fijando canal exacto + componentes (`rustfmt`, `clippy`, `llvm-tools`) y targets: kernel `x86_64-unknown-none`, `aarch64-unknown-none`; bootloader `x86_64-unknown-uefi`, `aarch64-unknown-uefi`.
- **QEMU como entorno de ejecución único v1**: x86_64 `q35` + OVMF; AArch64 `virt` + AAVMF. Firmware con versión fijada y checksum en `tools/qemu/`.
- **CI GitHub Actions** (Fase 1): fmt, clippy `-D warnings`, tests host, `cargo check` cruzado ambos targets, smoke QEMU x86_64 (AArch64 al existir imagen), `cargo audit` programado.
- Todo comando de build/test se documenta en `docs/development/BUILD.md` **después** de ejecutarlo; hasta entonces la doc dice explícitamente que no está verificado.

## Alternativas consideradas

### Alternativa 1: Toolchain del sistema operativo del host sin rustup
- **Por qué no**: Windows no trae Rust de sistema; rustup es la vía reproducible y por usuario.

### Alternativa 2: Solo CI remota (sin QEMU local)
- **Ventajas**: cero instalación local.
- **Inconvenientes**: ciclo de depuración de boot lentísimo; inaceptable para kernel.
- **Por qué no**: CI es red de seguridad, no sustituto del bucle local.

## Consecuencias

### Positivas
- Builds reproducibles entre host y CI; evidencia por arquitectura desde Fase 1.

### Negativas
- Primera semana del proyecto depende de instalación manual autorizada.

### Riesgos
- Firmware OVMF/AAVMF no redistribuible en CI sin licencia clara → mitigación: descargar en CI desde fuente oficial con checksum fijado, nunca versionar binarios firmware sin verificar licencia.

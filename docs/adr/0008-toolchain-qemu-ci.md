# ADR-0008: Toolchain fijado, QEMU y CI por arquitectura

**Fecha**: 2026-12-17
**Estado**: aceptado (verificado en el host durante el spike NBL-9; evidencia en `docs/development/BUILD.md`)
**Decisores**: Arquitecto del sistema, QA Engineer

## Contexto

La auditoría Fase 0 confirmó host sin Rust/QEMU/`gh`. Tras instalar el toolchain (autorizado), el spike NBL-9 reveló dos hechos verificados: (1) el crate `x86_64` usado por `bootloader_api`/`uart_16550` requiere `feature(abi_x86_interrupt)` — nightly; Fase 4 (IDT/excepciones) también lo necesita; (2) el host Windows sin Visual Studio Build Tools no tiene `link.exe` (MSVC) y la ruta windows-gnu carece de `as.exe` para `dlltool` (raw-dylib). QEMU 11.1.0, OVMF/AAVMF (edk2-stable202611-r1) y `gh 2.108.0` quedaron verificados.

## Decisión

- **Toolchain nightly pinneado por fecha** (`nightly-2026-12-16`) para **todo el workspace**, con componente `llvm-tools` y targets `*-unknown-none` + `*-unknown-uefi` de x86_64 y AArch64. Sin canal flotante: builds reproducibles.
- **Host `x86_64-pc-windows-msvc`** + Visual Studio Build Tools (carga de trabajo VC++): la ruta estándar y probada en Windows para Rust OS. El intento intermedio con host `x86_64-pc-windows-gnu` se descartó con evidencia: (1) el build system interno del crate `bootloader` falla al enlazar cuando la ruta del usuario contiene espacios ("Kelly Tatiana") con el linker GCC; (2) `dlltool`/raw-dylib de `getrandom` requiere `as.exe` no incluido en el self-contained de rustup (se instaló WinLibs para binutils GNU, que queda disponible para utilidades). El kernel y los targets bare-metal no dependen del ABI del host.
- **QEMU 11.1.0** como entorno de ejecución único v1: x86_64 `q35`+OVMF, AArch64 `virt`+AAVMF. Firmware de rust-osdev/ovmf-prebuilt `edk2-stable202611-r1` descargado con SHA256 fijado (`B8D88DF5…2354`) a `build/firmware/` (gitignoreado, nunca versionado).
- **CI GitHub Actions**: runners ubuntu con el mismo pin nightly; fmt + clippy `-D warnings` + check por crate (`-p nebulosa-kernel -p nebulosa-hal` para targets bare-metal, `-p boot` para las tools de host — `--workspace` con `--target` rompería las tools host). `cargo audit` programado (pendiente de añadir).
- Los comandos verificados viven en `docs/development/BUILD.md`.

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

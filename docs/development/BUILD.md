# Guía de build — Nebulosa OS

**Verificado el 2026-12-17 en el host de desarrollo** (Windows, `x86_64-pc-windows-msvc`):

- `rustc 1.100.1 (20ddd0171 2026-11-25)`, `cargo` y `rustup 1.29.3`.
- Toolchain fijado en `rust-toolchain.toml` (canal `1.100.1`, componentes `rustfmt`, `clippy`, `llvm-tools`).
- Targets instalados: `x86_64-unknown-none`, `aarch64-unknown-none`, `x86_64-unknown-uefi`, `aarch64-unknown-uefi`.

> Nota: rustup se instaló sin las prerequisites MSVC; para los targets bare-metal `*-unknown-none` no hacen falta. Los binarios de host (`tools/`) pueden requerirlas si enlazan código MSVC — se documentará si aparece el caso.

## Comandos verificados (desde la raíz del repo)

```powershell
cargo fmt --all -- --check
cargo clippy --workspace --target x86_64-unknown-none -- -D warnings
cargo clippy --workspace --target aarch64-unknown-none -- -D warnings
cargo check --workspace --target x86_64-unknown-none
cargo check --workspace --target aarch64-unknown-none
```

Resultado (2026-12-17): todos con exit 0. Nivel de evidencia: **compilado**, no boot (QEMU pendiente de verificar, ver abajo).

Si `cargo` no está en el `PATH` de una shell antigua, reinicia la terminal tras instalar rustup o usa `%USERPROFILE%\.cargo\bin\cargo.exe`.

## Pendiente de verificación

- **QEMU** (`qemu-system-x86_64` / `qemu-system-aarch64`) + firmware OVMF/AAVMF: instalación autorizada vía winget en curso al escribir esto; no se afirma hasta ejecutar `qemu-system-x86_64 --version`.
- **GitHub CLI (`gh`)**: ídem; necesario para PRs/releases desde este host.
- Smoke boot en QEMU: Fase 2 (spike ADR-0002). Hasta entonces no existe imagen bootable.

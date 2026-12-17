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

## QEMU (verificado 2026-12-17)

- Instalado vía winget (`SoftwareFreedomConservancy.QEMU` 11.1.0, instalador `qemu-w64-setup-20260811.exe`, hash verificado por winget).
- `qemu-system-x86_64.exe --version` → `11.1.0 (v11.1.0-12130-ge470268ff4)` ✔
- `qemu-system-aarch64.exe --version` → `11.1.0 (v11.1.0-12130-ge470268ff4)` ✔
- Ruta: `C:\Program Files\QEMU\`. **Pendiente:** firmware UEFI OVMF (x86_64) y AAVMF (aarch64) — el paquete Windows no los incluye; descargar con checksum y documentar aquí (tarea NBL-8).

## Pendiente de verificación

- **GitHub CLI (`gh` 2.108.0)**: instalado (`C:\Program Files\GitHub CLI\gh.exe`) pero **sin autenticar** (`gh auth status` → no logueado). Requiere `gh auth login` del usuario. Los push por HTTPS ya funcionan vía credential manager.
- Firmware OVMF/AAVMF y smoke boot en QEMU: Fase 2 (spike ADR-0002, tarea NBL-9). Hasta entonces no existe imagen bootable.

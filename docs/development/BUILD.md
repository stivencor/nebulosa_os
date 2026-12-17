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
- Ruta: `C:\Program Files\QEMU\`.

### Firmware UEFI OVMF/AAVMF (verificado 2026-12-17)

Fuente oficial: [rust-osdev/ovmf-prebuilt](https://github.com/rust-osdev/ovmf-prebuilt), release `edk2-stable202611-r1` (edk2 stable202611). Se descarga a `build/firmware/` (gitignoreado, nunca versionado — ADR-0008).

```powershell
New-Item -ItemType Directory -Force -Path build\firmware | Out-Null
Invoke-WebRequest -Uri "https://github.com/rust-osdev/ovmf-prebuilt/releases/download/edk2-stable202611-r1/edk2-stable202611-r1-bin.tar.xz" -OutFile build\firmware\edk2-stable202611-r1-bin.tar.xz
# Checksum fijado (SHA256): B8D88DF5E1E8C485B133E704BB8C2BF73B054FB721DE6832E8F926319A923554
(Get-FileHash build\firmware\edk2-stable202611-r1-bin.tar.xz -Algorithm SHA256).Hash
tar -xf build\firmware\edk2-stable202611-r1-bin.tar.xz -C build\firmware
```

Contenido relevante: `edk2-stable202611-r1-bin/x64/{code,vars}.fd` y `aarch64/{code,vars}.fd`.

**Smoke boot verificado (ambas arquitecturas):**

```powershell
# x86_64 (OVMF)
qemu-system-x86_64 -m 256 `
  -drive if=pflash,format=raw,file=build/firmware/edk2-stable202611-r1-bin/x64/code.fd,readonly=on `
  -drive if=pflash,format=raw,file=build/firmware/edk2-stable202611-r1-bin/x64/vars.fd `
  -serial file:serial-x64.log -display none -no-reboot
# → serial-x64.log contiene: "BdsDxe: No bootable option or device was found." (sin disco, esperado)

# AArch64 (AAVMF en máquina virt)
qemu-system-aarch64 -M virt -cpu cortex-a57 -m 256 `
  -drive if=pflash,format=raw,file=build/firmware/edk2-stable202611-r1-bin/aarch64/code.fd,readonly=on `
  -drive if=pflash,format=raw,file=build/firmware/edk2-stable202611-r1-bin/aarch64/vars.fd `
  -serial file:serial-aarch64.log -display none -no-reboot
# → serial-aarch64.log contiene: "UEFI firmware (version ...)" + banner BdsDxe
```

Nivel de evidencia alcanzado: **firmware operativo en ambas arquitecturas** (el kernel todavía no arranca — Fase 2, NBL-9).

## Pendiente de verificación

- **GitHub CLI (`gh` 2.108.0)**: instalado (`C:\Program Files\GitHub CLI\gh.exe`) pero **sin autenticar** (`gh auth status` → no logueado). Requiere `gh auth login` del usuario. Los push por HTTPS ya funcionan vía credential manager.
- GitHub CLI (`gh` 2.108.0): autenticado ✔ (sesión `stivencor`). PATH de sesión pendiente de refresco del usuario; usar ruta completa mientras tanto.
- Smoke boot del kernel en QEMU: Fase 2 (spike ADR-0002, tarea NBL-9). El firmware ya está verificado (ver arriba).

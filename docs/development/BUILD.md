# Guía de build — Nebulosa OS

**Verificado el 2026-12-17 en el host de desarrollo** (Windows, host `x86_64-pc-windows-gnu`):

- Toolchain: `nightly-2026-12-16` (pin por fecha — ver ADR-0008), componentes `rustfmt`/`clippy`/`llvm-tools`, targets `x86_64-unknown-none`, `aarch64-unknown-none`, `x86_64-unknown-uefi`, `aarch64-unknown-uefi`.
- Host windows-gnu + binutils GNU (WinLibs) en el PATH para `as.exe`/`dlltool` (necesarios por raw-dylib de `getrandom` en crates de host como `bootloader`).
- Motivo del nightly: el crate `x86_64` (usado por `bootloader_api`/`uart_16550`) requiere `feature(abi_x86_interrupt)`; Fase 4 lo necesita igualmente.

## Comandos verificados (desde la raíz del repo)

```powershell
cargo fmt --all -- --check
cargo clippy -p nebulosa-kernel -p nebulosa-hal --target x86_64-unknown-none -- -D warnings
cargo clippy -p nebulosa-kernel -p nebulosa-hal --target aarch64-unknown-none -- -D warnings
cargo clippy -p boot -- -D warnings
cargo check -p nebulosa-kernel -p nebulosa-hal --target x86_64-unknown-none
cargo check -p nebulosa-kernel -p nebulosa-hal --target aarch64-unknown-none
cargo check -p boot
```

Resultado (2026-12-17): todos con exit 0. Nivel de evidencia: **compilado**.

> Nota: `--workspace` con `--target <bare-metal>` rompería `tools/boot` (crate de host con `std`); usar siempre `-p` por crate como arriba.

### Firmware Limine (verificado 2026-12-17)

Fuente oficial: [limine-bootloader/limine](https://github.com/limine-bootloader/limine) release `v12.12.0`, asset `limine-binary.zip` → `build/firmware/limine/`.

```powershell
New-Item -ItemType Directory -Force -Path build\firmware\limine | Out-Null
Invoke-WebRequest -Uri "https://github.com/limine-bootloader/limine/releases/download/v12.12.0/limine-binary.zip" -OutFile build\firmware\limine\limine-binary.zip
# Checksum fijado (SHA256): 94A02D9F4E35708FB3320B3CF371C7D2B8DD7500E4D71B67642BAF8DD626E64B
(Get-FileHash build\firmware\limine\limine-binary.zip -Algorithm SHA256).Hash
Expand-Archive build\firmware\limine\limine-binary.zip -DestinationPath build\firmware\limine -Force
```

## Boot spike x86_64 (NBL-9, verificado)

```powershell
cargo build -p nebulosa-kernel --target x86_64-unknown-none
cargo run -p boot -- target/x86_64-unknown-none/debug/nebulosa-kernel
```

El harness (`tools/boot`) construye `target/boot/uefi.img` con `UefiBoot`, arranca QEMU con OVMF y aserta: banner `Nebulosa OS x86_64 boot OK` en el log de serie + exit code 0x10 de QEMU → imprime `BOOT SPIKE OK`.

### Vía Limine (elegida en ADR-0002, verificado — única vía tras NBL-4)

Requiere Docker (para xorriso) y el firmware Limine descargado (ver arriba):

```powershell
cargo build -p nebulosa-kernel --target x86_64-unknown-none --config "target.x86_64-unknown-none.rustflags=['-C','code-model=kernel','-C','relocation-model=static','-C','link-arg=-Tkernel/linker.ld']"
cargo run -p boot --bin mkiso -- target/x86_64-unknown-none/debug/nebulosa-kernel
```

El harness construye la ISO híbrida (BIOS+UEFI) en `target/limine/nebulosa.iso` (xorriso vía Docker), instala los stages BIOS con `limine.exe`, arranca QEMU con OVMF y aserta banner + HHDM + framebuffer → imprime `LIMINE SPIKE OK`.

Resultado (2026-12-17, con `hal::BootInfo` de NBL-4): `LIMINE SPIKE OK` — banner por serie, hhdm offset `0xffff800000000000`, 34 regiones (usable `0xcdff000` bytes), framebuffer 1280×800 bpp=32 fmt=Rgb.

### Vía AArch64 (NBL-7, verificado)

```powershell
cargo build -p nebulosa-kernel --target aarch64-unknown-none --config "target.aarch64-unknown-none.rustflags=['-C','code-model=small','-C','relocation-model=static','-C','link-arg=-Tkernel/linker.ld']"
cargo run -p boot --bin mkiso -- aarch64 target/aarch64-unknown-none/debug/nebulosa-kernel
```

El harness crea la ISO con `BOOTAA64.EFI`, arranca `qemu-system-aarch64 -M virt -cpu cortex-a57` con AAVMF y hace polling del log (timeout 120 s) — sin isa-debug-exit en ARM, la salida del kernel es por **semihosting QEMU** enrutada a `target/limine/semihosting.log` (chardev) y la salida es determinista vía `SYS_EXIT`.

Resultado (2026-12-17): `LIMINE aarch64 SPIKE OK` — banner, hhdm offset `0xffff000000000000` (el HHDM de aarch64 difiere del de x86_64), 25 regiones (usable `0xe1a0000` bytes). El framebuffer es `None` en `virt` sin display device (honesto, no un fallo). La PL011 real (MMIO) requiere page tables propias del kernel — Fase 3+; el spike usa semihosting precisamente porque el HHDM de Limine solo mapea RAM (verificado con `-d int`: Data Abort en el acceso MMIO directo).

> Nota: la variante `boot-bootloader` (crate rust-osdev) se **eliminó** al aterrizar NBL-4, según lo previsto en ADR-0002; su evidencia vive en el historial de git (PR #2) y en el ADR.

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

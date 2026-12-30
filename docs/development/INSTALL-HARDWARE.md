# Instalación en hardware físico (NBL-70)

Guía para arrancar Nebulosa OS en un equipo x86_64 físico desde USB.
**Nivel de evidencia 5** según `project/RELEASE_POLICY.md` — requisito para
la puerta de 1.0.0 estable.

> Nunca instales sobre el disco del sistema: el kernel corre desde el USB y
> no persiste datos. La prueba es de solo lectura excepto el propio USB.

## 1. Requisitos

- PC x86_64 con BIOS legacy o UEFI (64-bit).
- USB ≥ 64 MB (se borra por completo).
- Opcional pero recomendado: adaptador USB↔serie (COM1, 115200 8N1) para
  capturar el log completo de smokes — la evidencia del nivel alcanzado.
- Las ISOs verificadas de la distribución (`nebulosa-x86_64.iso` /
  `nebulosa-aarch64.iso` con su `SHA256SUMS.txt`).

## 2. Preparar el USB

### Ruta A — BIOS legacy (recomendada para PC viejos)

1. Formatea el USB como FAT32 con **una** partición (empieza en 1 MiB;
   `limine bios-install` escribe el stage 1.5 en el hueco del MBR).
2. Copia al raíz del USB:
   - `boot/nebulosa-kernel` (ELF del kernel),
   - `limine-bios.sys`,
   - `limine.conf` (ver §4).
3. Instala el stage de arranque (sustituye `\\.\PhysicalDriveN` por el USB —
   **verifica el número de disco dos veces**):
   ```powershell
   build\firmware\limine\limine-binary\limine-tool-windows-x86\limine.exe bios-install \\.\PhysicalDrive3
   ```

### Ruta B — UEFI (PC modernos)

1. Formatea el USB como FAT32.
2. Copia al raíz:
   - `EFI\BOOT\BOOTX64.EFI`,
   - `boot/nebulosa-kernel`,
   - `limine-bios.sys`,
   - `limine.conf`.

## 3. Arrancar y leer resultados

- **Pantalla (GOP):** barras de progreso blancas — una por etapa completada.
  Si la pantalla muestra 99 barras + dígitos, es un panic: la primera cifra
  es la línea y la segunda la columna del `panic!`/`expect` en `main.rs`.
- **Serie (COM1):** la suite de smokes completa; `[ready]` = éxito total.
  Los smokes que dependen de hardware ausente fallan honestamente
  (`[storage]` sin AHCI/SATA, p. ej. solo NVMe).

## 4. `limine.conf`

```text
timeout: 0

/Nebulosa OS
    protocol: limine
    path: boot():/boot/nebulosa-kernel
```

## 5. Riesgos conocidos (del diagnóstico de NBL-62)

1. **LA57 (paging de 5 niveles):** si la firmware expone CPUID.7.ECX.LA57,
   Limine 12.12.0 puede panicear en `Enabling paging...`. En metal desnudo
   LA57 suele estar desactivado (el fallo se observó bajo Hyper-V/NEM y
   WHPX sin máscara de CPUID). Si ocurre: probar otro firmware/PCIe
   settings, o una Limine con el caso corregido.
2. **PS/2 vs USB HID:** teclado y ratón usan PS/2 (IRQ1/IRQ12). En equipos
   solo-USB, la emulación legacy del chipset puede no cubrir el runtime →
   `[kbd]`/`[mouse]`/`[desktop]` pueden fallar sin que sea un bug del kernel.
3. **AHCI real:** los timings y los cap del HBA difieren del QEMU; el smoke
   es de solo lectura (LBA 0).
4. **GOP/VGA:** en UEFI el framebuffer viene del GOP; en BIOS, del VBE. El
   kernel usa el que Limine entregue (el diag de barras funciona con ambos).

## 6. Cómo registrar la evidencia

- Modelo de equipo y firmware (BIOS/UEFI, versión).
- Salida completa por serie (si hubo) o foto de la pantalla con las barras.
- Smokes en verde/rojo, con la nota honesta de los dependientes de hardware.
- Con eso, actualizar NBL-70 en Jira; con nivel 5 documentado, la puerta de
  1.0.0 estable queda cumplida (o su excepción, según RELEASE_POLICY).

# Changelog

Formato basado en [Keep a Changelog](https://keepachangelog.com/es-ES/1.1.0/).
Versionado: [SemVer](https://semver.org/lang/es/) — ver `project/RELEASE_POLICY.md`.

## [Unreleased]

## 0.9.0-rc.2 — 2026-12-30

Re-release de corrección: **las ISO de rc.1 no podían arrancar el kernel
desde CD** (faltaba `limine-bios.sys`, stage 3 de Limine). Tag rc.1
eliminado y assets regenerados. Niveles de soporte sin cambios: x86_64
**Beta**, aarch64 **Beta**.

Evidencia: `SPIKE OK` en x86_64 y aarch64 desde la ISO (QEMU/TCG con UEFI,
AHCI y disco de prueba FAT32); suite completa hasta `[ready]`. Boot BIOS
desde CD verificado también. En CPU física vía WHPX la suite pasa con LA57
enmascarado (ver riesgos en `docs/development/INSTALL-HARDWARE.md`).

## 0.9.0-rc.1 — 2026-12-29

- **Corregido (crítico): las ISO publicadas no podían arrancar un kernel desde
  CD.** `tools/boot/src/mkiso.rs` no copiaba `limine-bios.sys` (stage 3) al
  raíz de la ISO: Limine 12.12.0 entra en panic "Stage 3 file not found"
  antes de entregar el control. Ahora se copia; la ISO x86_64 arranca el
  kernel desde CD verificado en QEMU/SeaBIOS (suite de smokes hasta
  `[traits]`; `[storage]` falla solo si la máquina no tiene controlador
  AHCI, p. ej. QEMU mínimo sin disco).
- `serial` (x86_64): salida COM1 reescrita **no bloqueante** (sondeos LSR
  acotados y descarte en stall). El crate `uart_16550` gira sin límite en
  `init()`/`send_raw()` cuando la 16550 nunca reporta lista, lo que colgaba
  el boot en silencio (VirtualBox con la UART ausente o estancada).
- `vga` (x86_64): la consola de texto 0xB8000 se sustituye por diagnóstico
  de **barras de píxeles sobre el framebuffer de Limine** (el HHDM de
  Limine no mapea el hueco VGA no-RAM: escribir 0xB8000 provoca #PF). El
  panic imprime payload y línea/columna como barras contables sin OCR.
- Boot: marcadores de etapa (una barra `#` por línea de log completada) y
  trazas por puertos VMMDev/QEMU debug (0x504/0x402) para depuración solo
  en hipervisor.

## 0.9.0-rc.1 — 2026-12-29

Release candidato según project/RELEASE_POLICY.md (prerelease: la puerta de 1.0.0 estable exige hardware real documentado o excepción aprobada — pendiente). Niveles de soporte: x86_64 **Beta** (suite completa en QEMU), aarch64 **Beta** (smokes + preemption en QEMU).

- Fase 18 (NBL-69): esta distribución — imágenes .iso híbridas BIOS+UEFI (Limine) para x86_64 y aarch64, verificadas por boot en QEMU, publicadas con checksums SHA256.
- Fases 2-17 consolidadas: boot Limine, HAL traits, interrupciones (APIC/IO-APIC/GIC), memoria, procesos y multitarea, x86_64 completo, aarch64 completo, HAL y drivers (teclado, AHCI), filesystem (VFS, ramfs, FAT32 con fuzz), servicios e IPC (syscalls, endpoints, fs sobre IPC), seguridad (W^X, SMEP/SMAP, contención de faults), escritorio (taskbar, ventanas, ratón, terminal), paridad de smokes.



### Añadido

- Fase 0: auditoría de entorno, plan maestro, propuesta de arquitectura, roadmap
  por fases (0–18), estrategias de testing/seguridad/release, registro de riesgos
  y ADRs 0001–0008 (estado: propuesto).
- Instrucciones de proyecto para agentes en `AGENTS.md`.
- Fase 1 (inicio): workspace Cargo `no_std` (`kernel` + `hal`), `rust-toolchain.toml`
  fijado a 1.100.1, CI de formato/clippy/check en ambos targets, guía `docs/development/BUILD.md`.
- Fase 2: kernel arranca por UEFI en QEMU x86_64 (spikes `bootloader` crate y
  Limine; ADR-0002 aceptado con Limine como vía única), tool `tools/boot` con
  harness determinista (banner + exit code), firmware OVMF/Limine con checksums.
- Fase 2 (NBL-4): `hal::boot::BootInfo` propio (memoria, framebuffer, HHDM)
  con tests en host y glue Limine→BootInfo verificado en QEMU; variante
  `boot-bootloader` eliminada según ADR-0002.
- Fase 2 (NBL-7): boot AArch64 verificado en QEMU (`virt` + AAVMF + Limine
  BOOTAA64.EFI), misma `hal::BootInfo`; consola de spike por semihosting y
  salida determinista (la PL011 real requiere page tables propias, Fase 3+).
- Fase 3 (NBL-13/12/11): frame allocator bitmap (19 tests host), init del
  kernel ordenado `[boot]→[mem]→[ready]` con allocator sobre memoria real, y
  smoke QEMU automático por arquitectura en CI.
- Fase 4 (NBL-16, en curso): crate `architectures/x86_64` (serial/exit/IDT
  con `abi_x86_interrupt`); handlers breakpoint/divide/page-fault/GPF;
  smoke de breakpoint deliberado manejado y continúa.
- Fase 4 (NBL-15, en curso): timer PIT ~100 Hz con PIC remapeado y IRQ0;
  smoke de ticks en el boot x86_64. Requiere deshabilitar el local APIC que
  el firmware UEFI deja con LVT LINT0 enmascarado (evidencia `qemu -d int`).
- Fase 4 (NBL-17, en curso): crate `architectures/aarch64` (consola + vector
  table EL1 propia); smoke BRK manejado con continuación en aarch64. Descubrimientos
  documentados: SPSel=0 al entrar (vectores por fila SP0), SP_EL1 diminuto de
  Limine (stack de excepción estático propio), FP/SIMD deshabilitado por el
  firmware (CPACR_EL1) y PHDRs de 64K sin permisos mixtos en el loader AArch64.
- Fase 5 (NBL-20/19, en curso): heap del kernel first-fit (29 tests host) y
  paginación x86_64 verificada en QEMU (mapeo W^X de páginas nuevas vía CR3+HHDM).
- Fase 5 (NBL-21, en curso): paginación AArch64 en investigación — walk de
  tablas implementado, cadena persistente verificada, mapeo pendiente del
  decode exacto del esquema de traducción de Limine (T1SZ=17, documentado).
- Fase 6 (NBL-22/25/27, en curso): context switch por pila en x86_64, scheduler
  preemptivo round-robin (PIT + hook, contador de ticks atómico) y address
  spaces por proceso en ambas arquitecturas (CR3 en x86_64, TTBR0 en aarch64).
- Fase 6 (NBL-28, en revisión): preemption aarch64 verde — timer virtual EL1 +
  GICv3 (ICC_* system registers), hook de preemption y switch de contexto con
  TTBR0 por hilo. Descubrimientos de plataforma: QEMU TCG fuerza M=EL1h en la
  entrada de excepciones a EL1 (los stubs corren con SPSel=1; el SP
  interrumpido vive en SP_EL0) y el eret diferido exige salvar SPSR/ELR en el
  frame de excepción por hilo (ADR-0009). Smoke: dos hilos alternan por IRQ
  con aislamiento de address spaces mantenido (Boot en QEMU, no hardware).
- Fase 6 (NBL-23, en revisión): primer proceso userspace — ring 3 (x86_64:
  GDT+TSS con RSP0, gate `int 0x80` DPL=3 única, iretq) y EL0 (aarch64: SVC,
  vector 0x400), con W^X en páginas user y retorno seguro del control.
  Smoke: 3 round-trips proceso↔kernel en ambas arquitecturas (Boot en QEMU,
  no hardware). Pila kernel por proceso y copyin/copyout con PAN/SMAP
  quedan para la fase de procesos completa.
- Fase 7 (NBL-31, fusionada): Local APIC como fuente de interrupciones x86_64 (MMIO mapeado NO_CACHE, SPIV, EOI por registro) y timer LAPIC periodico calibrado por polling del PIT; 8259 completamente enmascarado. Hallazgo: con el LAPIC habilitado el PIC deja de entregar (LINT0 masked) - la calibracion no puede usar IRQs del PIT.
- Fase 7 (NBL-32, fusionada): framebuffer GOP - superficie de dibujo desde el kernel (clear/pixel/rect, orden de canales Rgb/Bgr) con set minimo de glifos 8x8; smoke verificado por readback del propio framebuffer.
- Fase 9 (NBL-36, fusionada): IO-APIC + teclado PS/2 - decoder de scancodes set 1 como logica pura en hal (7 tests host, 37 total), IRQ1 enrutada por IO-APIC (GSI 1 -> vector 33), buffer de eventos SPSC sin locks.
- Fase 9 (NBL-37, fusionada): traits HAL estables - ConsoleOut, TickSource y KeyEventSource consumidos por el kernel de forma arch-agnostica (misma funcion generica en ambas arquitecturas); NoKeyboard honesto para virt.
- Fase 9 (NBL-38, fusionada): almacenamiento AHCI read-only - enumeracion PCI, HBA BAR5, firma por D2H FIS (PxSIG no fiable en QEMU), motor de comandos READ DMA EXT; lectura de LBA 0 verificada contra el magic del harness. Causas raiz documentadas: layout del command header de QEMU (sin PxCTBA, CTBA en DW2/DW3), bit C del FIS H2D en byte 1, DBC del PRDT en entry+12.
- Fase 10 (NBL-40, fusionada): VFS + ramfs - nuevo crate nebulosa-fs (host-testable) con el trait Filesystem (contrato VFS estable) y un RamFs acotado (16 ficheros x 4 KiB, capacidad fija sin alloc); 11 tests host; smoke del kernel (create/write/read verificados por serial).
- Fase 10 (NBL-41, fusionada): FAT32 read-only - parser BPB/FAT/directorios/cluster chain como logica pura sobre un trait BlockRead (MemBlock en tests, AHCI en el kernel); fuzz host: 200 mutaciones xorshift sin panic; smoke lee HELLO.TXT desde una imagen FAT32 generada por el harness.
- Fase 11 (NBL-43, fusionada): syscalls v1 - dispatcher table-driven (nr=1 write con validacion de puntero de usuario, nr=2 get_ticks, nr=3 exit); syscalls desconocidas devuelven u64::MAX como error controlado; el stub del gate int 0x80 restaura los GP registers para que el valor de retorno llegue al usuario.
- Fase 11 (NBL-44, fusionada): IPC endpoints v1 - hal::ipc como logica pura (ring fijo 8x4 palabras, tokens de permiso, IpcError controlado, 7 tests host); syscalls nr=4 ipc_send / nr=5 ipc_recv sobre una tabla estatica del kernel con validacion de buffer de usuario; smoke loopback: payload enviado y recibido identico verificado por el proceso.
- Fase 11 (NBL-45, fusionada): servicio de fs sobre IPC - protocolo cliente/servicio v1 en el endpoint 1 (peticion READ con nombre de 24 bytes, respuesta con status/len/contenido de 16 bytes); el kernel registra el ramfs como backend via callback; el cliente ring 3 verifica el contenido recibido; handlers de IDT para #UD y #DF (IST propio) y targets jne del ensamblado a mano corregidos.
- Fase 11 (NBL-46, fusionada): multi-proceso v1 - dos procesos ring 3 con AddressSpaces propios y cambio cooperativo via syscall yield (nr=6); contexto inicial fabricado para el segundo proceso; terminacion autoverificada (ambos procesos deben avanzar); el kernel tail restaura el CR3 boot.
- Fase 12 (NBL-48, fusionada): hardening W^X/SMEP/SMAP - CR4 con SMEP+SMAP habilitados en init (antes SMAP se limpiaba); guard STAC/CLAC en los accesos del kernel a VAs de usuario; verificacion W^X de PTEs en boot (codigo RX, datos RW+NX); runner QEMU con -cpu max (qemu64 no expone SMEP/SMAP).
- Fase 12 (NBL-49/NBL-50, fusionadas): contencion de faults ring 3 - el handler #PF distingue faults de usuario (RPL 3), los loguea (proceso/rip/cr2) y termina de forma controlada via reescritura del frame hacia el kernel tail; root cause del defecto de entrega: los gates de la IDT conservaban el CS de Limine tras el switch de GDT (solo 0x80 estaba parcheado) - fix: repuntar los 256 gates al kernel CS.
- Fase 12 (NBL-51, fusionada): auditoria unsafe + checklist de SECURITY_STRATEGY - inventario por crate (~98% documentado con invariantes), deny(unsafe_code) en nebulosa-fs, checklist de cumplimiento con evidencia enlazada y pendientes marcados (PAN/UAO, caps por proceso, ASLR).
- Fase 13 (NBL-53, fusionada): blitter 2D + fuente bitmap como logica pura en hal::gfx (Surface sobre buffer lineal 32 bpp: write/read_pixel con bounds, fill, fill_rect con clipping, stroke_rect, blit_glyph, text) - framebuffer.rs (x86_64) delega y el unico unsafe queda en la frontera arch; 6 tests host nuevos (50 en hal); smoke [fb] verificado por readback sobre la logica host-testeada.
- Fase 13 (NBL-54, fusionada): framebuffer userspace - AddressSpace::map_user_frame mapea un frame fisico existente como pagina de usuario (RW, NX); el GOP (~1000 paginas) mapeado en el espacio del proceso A (solo A); A escribe 4 pixeles desde ring 3 y el kernel los verifica via HHDM en ambos caminos de terminacion. Aislamiento verificado a maquina: B escribe al VA del fb (sin mapeo) y el fault contenido debe coincidir con la expectativa (proceso+cr2) registrada via set_expected_fault. El intento de LECTURA tambien verificado (err=0x4, comparando proceso+cr2+codigo de error).
- Fase 13 (NBL-55, fusionada): blitter de copia - Surface::copy_rect con clipping y solapamiento (memmove por fila, orden de filas por direccion); delegado en framebuffer.rs y verificado en el panel real por readback (+copy_rect); 4 tests host nuevos (54 en hal).
- Fase 14 (NBL-57, fusionada): ventanas + compositor v1 - hal::gfx::draw_window (borde, title bar 8px con foco activo/inactivo, body) como logica pura host-testeada; smoke [win]: 2 ventanas compuestas y swap de foco verificados por readback en el panel GOP. Foco por teclado (NBL-58): un make sintetico por feed_synthetic fluye por el ring del IRQ1 y el compositor hace polling con read_event - el evento Press alterna el foco verificado por readback; contenido por ventana (etiquetas A/B en el body).
- Fase 15 (NBL-61, fusionada): shell del escritorio v1 - hal::gfx::Desktop + draw_desktop (fondo, taskbar 16px al pie con botones 64x12 por ventana que reflejan el foco, ventanas encima con etiqueta de contenido); smoke [desktop]: taskbar/botones/ventanas + foco/arrastre verificados por readback.
- Fase 17 (NBL-67, fusionada): paridad de smokes en aarch64 - [ramfs] y [fat32-ram] (parser sobre imagen en RAM) anadidos al boot aarch64; suite verde en ambas arquitecturas con [ready] y SPIKE OK.
- Fase 15 (NBL-62, fusionada): raton PS/2 (IRQ12) + cursor - init del 8042 AUX (enable, config con IRQ12, defaults, data reporting, route IO-APIC 12->v44), decodificacion de paquetes de 3 bytes con saturacion del cursor a la pantalla, feed_synthetic por el mismo camino que el handler; el cursor 4x4 lo dibuja la composicion y se verifica por readback (movimiento + saturacion).
- Fase 16 (NBL-65, fusionada): app aislada como tercer proceso userspace - el modelo cooperativo generaliza a N=3 (yield round-robin, contadores y terminacion por proceso); el proceso C escribe su marca 0xCAFE en su pagina y la lee de vuelta (aislamiento comprobado por maquina); desktop de 3 ventanas con foco ciclico y arrastre.
- Fase 15 (NBL-63, fusionada): terminal v1 - hal::gfx::Term (R lineas de un glifo, scroll saturante, render de las filas visibles); smoke: 5 lineas con 3 visibles en el body de la ventana arrastrada, scroll verificado por readback de los glifos.
- Fase 14 (NBL-59, fusionada): arrastre basico - T alterna el foco y A/D/W/S arrastran la ventana enfocada 8 px via el ring del teclado; recomposicion completa por evento; verificado por readback (nueva posicion, vieja limpiada, la otra ventana intacta).
- Fase 8 (NBL-33, fusionada): PL011 real (MMIO) como consola del kernel aarch64 - UART0 de virt mapeada por TTBR1 (115200 8N1), semihosting solo para el exit determinista; el log completo del kernel sale por el archivo serial.
- Fase 8 (NBL-34, fusionada): GOP en aarch64 via ramfb - Limine inicializa el framebuffer con -device ramfb (800x600x32); port de la superficie de dibujo y smoke por readback.
- Fase 9 (NBL-36, fusionada): IO-APIC + teclado PS/2 - decoder de scancodes set 1 como logica pura en hal (7 tests host, 37 total), IRQ1 enrutada por IO-APIC (GSI 1 -> vector 33), buffer de eventos SPSC sin locks.
- Fase 9 (NBL-37, fusionada): traits HAL estables - ConsoleOut, TickSource y KeyEventSource consumidos por el kernel de forma arch-agnostica (misma funcion generica en ambas arquitecturas); NoKeyboard honesto para virt.
- Fase 7 (NBL-31, fusionada): Local APIC como fuente de interrupciones x86_64 (MMIO mapeado NO_CACHE, SPIV, EOI por registro) y timer LAPIC periodico calibrado por polling del PIT; 8259 completamente enmascarado. Hallazgo: con el LAPIC habilitado el PIC deja de entregar (LINT0 masked) - la calibracion no puede usar IRQs del PIT.
- Fase 7 (NBL-32, fusionada): framebuffer GOP - superficie de dibujo desde el kernel (clear/pixel/rect, orden de canales Rgb/Bgr) con set minimo de glifos 8x8; smoke verificado por readback del propio framebuffer.

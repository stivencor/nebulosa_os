# ADR-0009: Frames de excepción AArch64 autónomos (SPSR/ELR en el frame, SP por banco)

**Fecha**: 2026-12-21
**Estado**: aceptado (verificado en QEMU durante NBL-28; smoke de preemption verde)
**Decisores**: Arquitecto del sistema, Security Engineer (excepciones = superficie de seguridad)

## Contexto

NBL-28 (preemption aarch64) quedó bloqueada por data aborts con SP fantasma tras el primer tick del timer. La investigación con `qemu -d int` (`target/limine/int.log`) reveló dos hechos de plataforma verificados:

1. **QEMU TCG fuerza `M=EL1h` en toda entrega de excepción a EL1.** La entrada reporta `...to EL1 PC 0xffffffff80010080 PSTATE 0x3c5` (M=EL1h, SPSel=1) mientras el código interrumpido corría en EL1t (`SPSR 0x80000244`, SPSel=0). Consecuencia: dentro del stub, `mov x17, sp` lee **SP_EL1** (basura no inicializada, p. ej. `0x47228990`), no el SP del código interrumpido, que permanece intacto en **SP_EL0** hasta el `eret`.
2. **El eret diferido invalida el estado de bancos únicos.** El diseño de preemption congela el handler a mitad de camino (frame en el exc-stack del hilo interrumpido) y reanuda al hilo evictado mucho después, tras Switches de contexto y excepciones ajenas. `SPSR_EL1`/`ELR_EL1` son registros de banco único: el semihosting del otro hilo (entrada/eret simétricos de QEMU) los sobrescribe, y el `eret` diferido del hilo A restauraba el estado del hilo B → saltos a código equivocado con EC/estado inconsistente.

El error de manifestación era un SP "corrupto" a dirección física (`0x47228990`) con `FAR` igual al SP — coherente con (1), no con corrupción de pila.

## Decisión

- **El frame de excepción es autónomo**: los stubs guardan `SPSR_EL1` (slot 256) y `ELR_EL1` (slot 264) en el frame del exc-stack del hilo, y los **recargan desde el frame** antes del `eret`. El avance de ELR de un BRK escribe el **slot del frame**, no el banco (un write al banco lo pisa el epílogo y re-ejecuta el BRK infinitamente).
- **El SP interrumpido se selecciona por banco según el PSTATE interrumpido** (bit0 de `SPSR` = SPSel): EL1t → `mrs sp_el0` / restaurar `msr sp_el0`; EL1h → `mov sp` en la entrada / `mov sp` en el epílogo. Los vectores SP0 (0x080) y SPx (0x280) comparten stub con bifurcación.
- **El frame crece de 256 a 272 bytes**; el headroom del exc-stack pasa a 288 bytes (`top = base + len*8 - 288`) en `Thread::spawn`, `exceptions::init` y el contexto boot (que además carga `exc_stack_top` y `TTBR0` reales — antes 0).
- **El switch de contexto (`switch_to`) salva/restaura TTBR0** por hilo con `dsb ish` + `tlbi vmalle1is` + `dsb ish` + `isb`. Sin ASIDs todavía (NBL-23 los introduce y reemplaza el flush completo).

## Alternativas consideradas

### Alternativa 1: No congelar handlers (eret inmediato + reintento del tick)
- **Ventajas**: SPSR/ELR nunca se diferieren; stubs simples.
- **Inconvenientes**: el tick que interrumpe un handler se pierde; la semántica de preemption bajo handler cambia respecto a x86_64 (NBL-25).
- **Por qué no**: rompe la paridad de contrato con x86_64 y degrada el timing del scheduler.

### Alternativa 2: Guardar SPSR/ELR en el Context (no en el frame de excepción)
- **Ventajas**: frame de 256 bytes intacto.
- **Inconvenientes**: un mismo hilo puede anidar excepciones (IRQ dentro de sync); el Context solo tiene un slot → el nesting se pierde.
- **Por qué no**: el frame por-excepción es la estructura natural de anidamiento.

## Consecuencias

### Positivas
- Preemption aarch64 verificada end-to-end: dos hilos alternan por IRQ con su `AddressSpace` activo y aislamiento mantenido (smoke NBL-28, Boot en QEMU).
- Los handlers congelados sobreviven cualquier actividad del resto del sistema (semihosting incluido).
- Hallazgo de plataforma documentado: todo código aarch64 futuro (NBL-23 userspace, señales) hereda la regla "eret diferido ⇒ estado en frame".

### Negativas
- Frame de excepción 6 % más grande (272 vs 256 bytes); headroom del exc-stack sube a 288.
- `tlbi vmalle1is` completo en cada switch de contexto — coste aceptable en spike; se mitigará con ASIDs (NBL-23).

### Riesgos
- **Limitación conocida (`shortcut:` en código)**: `sync_stub` solo restaura el caso SP0 (BRK del boot corre en EL1t). Un sync guest desde un hilo EL1h restauraría el banco equivocado — en el spike todo sync desde hilo es fatal (no retorna); se cierra con las excepciones EL0/EL1 de NBL-23.
- QEMU vs hardware real: la fuerza de M=EL1h es comportamiento de QEMU TCG; en hardware el stub debe seguir siendo correcto por construcción (la bifurcación por SPSR es válida en ambos). Validación en hardware real pendiente (nivel 5 no alcanzado).

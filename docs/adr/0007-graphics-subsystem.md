# ADR-0007: Gráficos: framebuffer GOP, blitter propio, compositor userspace

**Fecha**: 2026-12-17
**Estado**: propuesto
**Decisores**: Graphics Engineer

## Contexto

Fases 13–15 exigen framebuffer → compositor → window manager → escritorio. El bootloader ya entrega framebuffer GOP (x86_64 vía `BootInfo`; AArch64 vía `uefi-rs`). No hay driver GPU en v1.

## Decisión

- **Framebuffer lineal GOP** como único dispositivo de salida v1, expuesto al subsistema gráfico userspace mediante mapeo controlado.
- **Blitter 2D software propio** (copias rect/bitmap, fuentes bitmap) en el subsistema gráfico; sin aceleración GPU en v1.
- **Compositor y WM en userspace** (ADR-0003): cada ventana renderiza en su buffer; el compositor compone y presenta; la entrada (teclado/ratón) llega como eventos IPC desde drivers.
- Formato de píxel negociado desde `BootInfo` (RGB/BGR, stride en píxeles); ningún cliente asume 32bpp fijo sin consultar.

## Alternativas consideradas

### Alternativa 1: Render directo al framebuffer por aplicación
- **Por qué no**: sin composición no hay ventanas ni aislamiento; cualquier app corrompe la pantalla (y potencialmente memoria mapeada).

### Alternativa 2: Driver GPU + aceleración desde el inicio
- **Por qué no**: coste enorme sin beneficio v1 en QEMU (`std`-VGA/virtio-gpu insuficiente); se reevalúa tras Fase 15 si el perfil lo exige.

## Consecuencias

### Positivas
- Pila gráfica testeable por píxel en QEMU (captura de framebuffer como aserción visual).
- Aislamiento: una app gráfica caída no corrompe a otras.

### Negativas
- Rendimiento software limitado; optimizaciones (dirty regions, doble buffer) entran en Fase 17 con medición.

### Riesgos
- Tearing/flicker en QEMU → mitigación: presentación por secciones sucias desde el diseño del compositor.

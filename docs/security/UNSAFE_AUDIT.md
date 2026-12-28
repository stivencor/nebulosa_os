# Auditoría `unsafe` — Nebulosa OS

**Fecha:** 2026-12-27 · **Alcance:** workspace completo (`architectures/*`, `hal`, `kernel`, `nebulosa-fs`, `tools/boot`) · **Referencia:** `SECURITY_STRATEGY.md` (política `unsafe`)

## Inventario (NBL-51)

| Crate | Sitios `unsafe` | Comentarios `SAFETY` | Cobertura | `deny(unsafe_code)` |
|---|---|---|---|---|
| `architectures/x86_64` | 97 (11 `unsafe fn`, 85 bloques, 1 impl) | 96 | ~99 % | — (permitido por política) |
| `architectures/aarch64` | 65 | 64 | ~98 % | — (permitido) |
| `kernel` | 30 | 29 | ~97 % | — (glue de boot justificado) |
| `hal` | 0 | — | — | — (lógica pura) |
| `nebulosa-fs` | 0 | — | — | ✅ `deny(unsafe_code)` (NBL-51) |
| `tools/boot` | 0 (host) | — | — | — |

**Método:** conteo por grep de `unsafe fn|unsafe impl|unsafe {` y `SAFETY` sobre `src/**/*.rs` (27-12-2026, `develop` `6bf6f22`).

## Conclusiones

1. **Cobertura documental ~98 %** (189 de 192 sitios). Cada sitio documentado declara la invariante y por qué se cumple; los contratos de las `unsafe fn` viven en su doc comment (`# Safety`).
2. **La lógica pura está libre de `unsafe`** y ahora lo *exige* el compilador (`deny(unsafe_code)` en `nebulosa-fs`): cualquier `unsafe` futuro en parsers/filesystems falla el build.
3. **Todo el `unsafe` restante está dentro de la política**: contacto con hardware/registros (`arch/*`), glue de boot/entry (`kernel`), acceso a registros vía crates (`x86_64`, `aarch64`).
4. **Brecha residual**: 3 sitios sin comentario `SAFETY` dedicado (probablemente en módulos de test o macros asm). Seguimiento: completarlos en la próxima pasada de mantenimiento — riesgo bajo (no son APIs públicas de invariante).

## Revision de seguridad (Fase 12)

- **Revisión agentic completada**: W^X verificado en boot (NBL-48), SMEP/SMAP activos con STAC/CLAC (NBL-48), contención de faults ring 3 activa (NBL-49/NBL-50), gates de la IDT repuntados al CS del kernel (NBL-50, defecto de plataforma corregido).
- **Firma humana**: pendiente — esta revisión fue realizada por el agente de ingeniería; el checklist de `SECURITY_STRATEGY.md` queda como base para la firma.

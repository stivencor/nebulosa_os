# Estrategia de seguridad — Nebulosa OS

## Modelo de amenazas (v1)

| Amenaza | Vector | Mitigación principal |
|---|---|---|
| Código userspace malicioso | Syscalls/IPC abusivos, punteros inválidos | Validación en cada syscall; IPC por capacidades; aislamiento de address space |
| Imagen de disco hostil | FS parser (FAT32 futuro) | Parser sin confiar: límites verificados, fuzzing, cero `unwrap` en parsers |
| Dispositivo DMA hostil/comprometido | Buffers sin IOMMU | IOMMU/SMMU cuando el hardware lo exponga (fase posterior); buffers del núcleo no mapeados a userspace por defecto |
| Explotación de `unsafe` en kernel | Invariantes rotos en HAL/drivers | Política `unsafe` (abajo), revisión obligatoria, `deny(unsafe_code)` fuera de `arch/*` |
| Cadena de suministro | Crates abandonadas/yanked | `DEPENDENCIES.md`: pinning, `cargo audit`, aprobación por ADR |
| Fuga de secretos del desarrollador | Tokens en repo/logs | Repo sin secretos; `.env` ignorado; escaneo de secretos en CI cuando sea posible |

## Política `unsafe`

- Permitido solo en `architectures/*`, `hal` (puntos de contacto con hardware) y en glue de FFI/bootloader justificado.
- Todo bloque `unsafe` lleva comentario `# Safety` con invariantes y por qué se cumplen.
- Todo `unsafe` nuevo en crates no-arquitectura requiere revisión del Security Engineer registrada en el PR.
- Prohibido Silicon Valley-style "solo funciona en QEMU": invariantes escritos para hardware real.

## Principios del sistema

- **Mínimo privilegio**: servicios userspace sin acceso directo a hardware; drivers en núcleo solo hasta Fase 9, migración a userspace evaluada con ADR posterior.
- **W^X**: ninguna página ejecutable y escribible a la vez. SMEP/SMAP (x86_64), PAN/UAO y PXN (AArch64) activos desde que haya userspace (Fase 6).
- **ASLR**: aleatorización de mappings del núcleo si el bootloader expone entropy (p. ej. `bootloader_api` con ASLR); si no, documentarlo como limitación.
- **Capacidades IPC**: acceso a servicios por endpoint con capacidad explícita, nunca por nombre global confiado.
- **Arranque seguro**: fuera del alcance v1 (se confía en firmware UEFI); documentado como limitación, no como defecto oculto.

## Respuesta ante incidentes

Vulnerabilidad en kernel: tarea Jira `security`, prioridad máxima, sin detalle público hasta fix; backport a ramas `release/*` vivas; nota en changelog del siguiente release. Nunca publicar exploits en issues abiertos.


## Checklist de cumplimiento (NBL-51, 2026-12-27)

| Principio | Estado | Evidencia |
|---|---|---|
| W^X (ninguna página ejecutable+escribible) | ✅ verificado en boot | NBL-48 (PR #35): PTEs de usuario afirmados RX/RW+NX en el smoke |
| SMEP/SMAP (x86_64) | ✅ activos con STAC/CLAC | NBL-48 (PR #35); runner con `-cpu max` |
| PAN/UAO + PXN (AArch64) | ⚠️ pendiente | tarea por crear (hardening AArch64) |
| Validación en cada syscall | ✅ rango de punteros + errores controlados | NBL-43 (PR #31) |
| IPC por capacidades | ⚠️ tokens v1; por-proceso pendiente | NBL-44 (PR #32); denegaciones BadToken/NotPermitted verificadas |
| Fuzzing del parser FS | ✅ 200 mutaciones xorshift sin panic | NBL-41 (PR #30) |
| `deny(unsafe_code)` en lógica pura | ✅ nebulosa-fs | NBL-51 (este PR) |
| Inventario `unsafe` documentado | ✅ ~98 % con invariantes | `UNSAFE_AUDIT.md` (NBL-51) |
| Contención de faults ring 3 | ✅ log + terminación controlada | NBL-49/NBL-50 (PRs #36/#37); fix IDT gates |
| ASLR del kernel | ⚠️ pendiente (limitación documentada) | mappings fijos del bootloader |
| Arranque seguro | fuera de alcance v1 (confianza en UEFI) | documentado arriba |
| Secretos en repo/logs | ✅ `.gitignore` cubre `.env*` | verificado NBL-51 |

**Pendientes programados:** PAN/UAO AArch64, capacidades IPC por proceso, ASLR. **Revisión:** agentic completada; firma humana pendiente.
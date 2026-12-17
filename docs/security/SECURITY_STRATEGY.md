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

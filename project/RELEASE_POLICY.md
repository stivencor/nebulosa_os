# Política de releases — Nebulosa OS

## Versionado

SemVer `MAYOR.MENOR.PARCHE`. Desarrollo: prereleases `0.1.0-alpha.1`, `0.9.0-rc.1`. Un snapshot de desarrollo **nunca** es release estable. Tags **anotados** `vX.Y.Z` sobre commits verificados; prohibido mover tags publicados.

## Puerta de release estable (todas obligatorias)

1. Issues del alcance en Jira completos con criterios verificados.
2. Builds x86_64 y AArch64 verdes en CI.
3. Tests/smoke QEMU verdes en ambas arquitecturas (o limitación documentada que rebaje el nivel de soporte declarado).
4. Sin defectos bloqueantes abiertos en Jira.
5. Revisión de seguridad completa (Fase 12 en adelante).
6. `CHANGELOG.md` y notas de release actualizadas.
7. Nivel de soporte declarado por arquitectura según evidencia (compilado / boot QEMU / hardware).

Publicación rutinaria autorizada por el usuario **si** el repo sigue privado o su visibilidad ya es la aprobada y no se expone información sensible. Cambiar visibilidad del repo requiere autorización expresa.

## Procedimiento

Verificar alcance y Jira → CI verde → rama `release/x.y.z` desde `develop` → changelog/notas → tag anotado → push → GitHub Release con artefactos (imágenes `.img` y checksums cuando existan) → enlace en Jira → actualización de versión del proyecto.

## Niveles de soporte por arquitectura

| Nivel | Significado |
|---|---|
| Experimental | Compila; sin garantía de arranque |
| Alpha | Arranca en QEMU con smoke test |
| Beta | Pasa suite de integración QEMU |
| Stable | Suite verde + hardware real documentado o excepción aprobada en el release |

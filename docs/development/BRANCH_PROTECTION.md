# Propuesta de protección de ramas — Nebulosa OS

Estado: **propuesta** (aplicar en GitHub → Settings → Branches requiere aprobación del propietario; es un cambio de configuración del repo).

## Reglas para `main` (estable)

- Pull Request obligatorio (sin push directo).
- Aprobaciones requeridas: 1 (el propietario puede auto-revisar hasta que haya más mantenedores).
- Checks requeridos: el job `check` de CI (fmt + clippy + check en ambos targets).
- Sin force-push ni borrado de rama.
- Tags de release: solo desde `main` (política en `project/RELEASE_POLICY.md`).

## Reglas para `develop` (integración)

- Pull Request obligatorio (sin push directo).
- Checks requeridos: el job `check` de CI.
- Sin force-push ni borrado.

## Flujo

`feature/<CLAVE>-desc` → PR a `develop` (CI verde) → PR `develop` → `main` para releases. `hotfix/...` y `release/x.y.z` según `project/RELEASE_POLICY.md`.

## Nota

Hasta que la protección esté activa, la disciplina es del equipo/orquestador: ningún push directo a `main`/`develop` (el histórico actual ya cumple esto: todo cambio entró por rama + PR).

# Legacy AuthZ Frontend Prototypes — Retired (Phase 1 / WP1.4)

The legacy `react-prototype/` and `angular-prototype/` directories previously stored raw Bearer JWTs in `localStorage.getItem("authz.token")`, violating the BFF + HttpOnly Cookie boundary established in `docs/authz-refactor-plan.md` (v3) and `Authorization.md` §3.1.

All IAM, Tenant, Organization, and Policy Catalog administration UIs run exclusively through the Portal BFF (`api-gateway` HttpOnly session cookie + CSRF + Dynamic Capability Manifest) inside `apps/web/admin-mfe` and `apps/web/studio-mfe` using the shared singleton `@platform/authz-sdk`.

# Kế Hoạch Refactor Toàn Diện Hệ Thống Phân Quyền & Multi-Tenant (Authorization v3)

- **Trạng thái:** Approved v3 — Tài liệu kế hoạch Authorization duy nhất của nền tảng (thay thế hoàn toàn Draft v2 2026-11-27 để đảm bảo nhất quán, tránh phân mảnh tài liệu).
- **Ngày cập nhật:** 2026-12-09
- **Kiến trúc đích:** Mô hình phân quyền lai 3 lớp (**Portal Capability Manifest + BFF** / **ODS Multi-Tenant RBAC + ABAC + OPA Partial Evaluation + PostgreSQL FORCE RLS** / **BPMP TBAC + SSoD/DSoD/DBoD + Task Elevation**) thống nhất qua **OpenID AuthZEN 1.0 PDP Router** (`OPA + OPAL`, bổ trợ `OpenFGA` cho đồ thị chia sẻ sâu), kết hợp **Phantom Token**, **IETF Txn-Token + RFC 8693 Delegation + SPIFFE/mTLS**, **Closure Table**, **Zookie**, **Tamper-Evident Audit + WORM**, và **Break-Glass Delegation**.
- **Ràng buộc bất biến:** Bảo toàn 100% [ADR-008](adr/ADR-008-embedded-authoritative-authorization.md) trên đường nóng commit Raft của `bpmp-engine` (zero network I/O, replay-deterministic, atomic `WriteBatch` audit), giữ tương thích ngược wire v1 (`buf breaking --against contracts/baseline/v1.binpb`), và nguyên tắc **Fail-Closed** tuyệt đối ở mọi tầng.
- **Phạm vi:** Toàn bộ 12 Go microservices (`apps/go/*`), 5 Rust services (`apps/rust/*` gồm `authz-control-plane` và `bpmp-engine`), shared libraries (`crates/*`, `go/platform/*`, `packages/frontend/*`), 10 Web/MFE apps (`apps/web/*`), 13 lược đồ PostgreSQL (**203 bảng**), hạ tầng local/staging (`platform/local/compose.infrastructure.yaml`, Helm charts), và CI/CD workflows.

---

## 0. Nguyên Tắc Triển Khai & Ma Trận Song Song Hóa

### 0.1. Nguyên tắc bất biến
1. **Lưới an toàn trước (Safety Net First):** Mọi lỗ hổng P0/P1 và cổng kiểm soát CI (route-walker, `verify-schema.sh`, tests) phải được vá và chạy xanh ở **Phase 0** trước khi tái cấu trúc sâu.
2. **Expand → Migrate → Contract:** Áp dụng nghiêm ngặt cho DB (`TEXT` → `UUID`, Composite PK/FK, `org_unit_closure`), Protobuf (`ACTOR_PROOF_TYPE_TXN_TOKEN` additive), API & Naming Taxonomy (Dual-Alias Map 1 chu kỳ release).
3. **Không nới Fail-Closed ở bất kỳ môi trường nào:** Bỏ toàn bộ chế độ fail-open tại `odsruntime`, `api-gateway`, `ods-shell`, `case-mfe`.
4. **Một nguồn sự thật duy nhất (Single Source of Truth):** Mọi quyền backend (`authz-manifest.yaml`) và capability UI (`mfe-capability-manifest.yaml`) khai báo qua GitOps, kiểm định tự động bằng CI Policy Linter.

### 0.2. Đánh giá khả năng chạy song song giữa các Phase (Conflict Analysis)

| Cặp Phase / WP | Có thể chạy song song? | Phân tích xung đột & Quy tắc thực thi |
| :--- | :---: | :--- |
| **Trong Phase 0:** `WP0.1` (`api-gateway`) ∥ `WP0.2` (`authz-control-plane`) ∥ `WP0.3` (Go microservices & `odsruntime`) ∥ `WP0.4` (Frontend + DB Audit triggers) ∥ `WP0.5` (CI) | **CÓ (Song song hoàn toàn)** | Chạm các vùng mã nguồn tách biệt (`apps/go/api-gateway`, `apps/rust/authz-control-plane`, `go/platform/odsruntime` + domain Go services, `apps/web/*` + `db/*`, `.github/*`). Chỉ cần kiểm tra chéo tên capability `notification-service` giữa WP0.1 và WP0.3. |
| **Phase 0 vs Phase 1** | **TUẦN TỰ (Phase 1 chờ Phase 0 xanh)** | Phase 1 sửa mạnh schema DB (`tenant_id UUID`, `FORCE RLS`), `api-gateway` BFF manifest và `ods-shell` SDK; chạy song song với vá nóng Phase 0 sẽ gây conflict nặng. **Ngoại lệ an toàn:** `WP1.1` (`contracts/authz/taxonomy.schema.json` + `tools/authz-lint/`) là mã mới hoàn toàn, không đụng file đang chạy nên có thể phát triển ngay sau khi hoàn tất Phase 0 hoặc song song cuối Phase 0. |
| **Trong Phase 1:** `WP1.1 + WP1.2` (Taxonomy/Manifests) ∥ `WP1.3` (DB UUID + FORCE RLS) ∥ `WP1.4` (`@platform/authz-sdk` + BFF + MFE) | **Song song từng phần** | `WP1.3` (DB/RLS) chạy hoàn toàn độc lập với `WP1.1/WP1.2` và `WP1.4` (Frontend SDK). Riêng phần `api-gateway` BFF trong `WP1.4` nên lấy schema capability từ `WP1.1/WP1.2` trước để khớp tuyệt đối tên `cap:*`. |
| **Phase 1 vs Phase 2** | **TUẦN TỰ** | Phase 2 (AuthZEN 1.0 + OPA/OPAL + `Txn-Token` + OPA Partial Eval SQL WHERE) phụ thuộc trực tiếp vào Canonical Naming (WP1.1–1.2), PostgreSQL `FORCE RLS` (WP1.3) và BFF Manifest (WP1.4). |
| **Trong Phase 2:** `WP2.1` (AuthZEN + OPA/OPAL Compose) ∥ `WP2.2` (`org_unit_closure`) ∥ `WP2.3` (`Txn-Token` + RFC 8693) | **Song song từng phần** | `WP2.2` (`authz-app`) chạy độc lập hoàn toàn với `WP2.1` và `WP2.3`; `WP2.4` (ODS Partial Eval) và `WP2.5` (xóa 5-layer PDP legacy) chạy ngay sau khi `WP2.1` + `WP2.3` sẵn sàng. |
| **Phase 2 vs Phase 3** | **TUẦN TỰ** | Phase 3 (TBAC, SSoD/DSoD/DBoD, Task Elevation qua `tctx.active_task_id`, OpenFGA phía sau AuthZEN Router) phụ thuộc trực tiếp vào `AuthZEN 1.0 + OPA + Txn-Token` của Phase 2. |
| **Phase 3 vs Phase 4** | **TUẦN TỰ (trừ WP4.2 Audit Schema)** | `WP4.2` (`audit.audit_events` hash chain + partition + WORM) có thể chuẩn bị song song cuối Phase 3; `WP4.1` (Zookie/Epoch), `WP4.3` (Break-Glass RFC 8693) và `WP4.4` (Ma trận 8 kiểm thử CI) cần hoàn tất sau Phase 3 để phủ cả DSoD/Task Elevation. |

---

## 1. Các Quyết Định Kiến Trúc Đã Chốt (Approved ADGs)

| Mã | Quyết định | Phương án đã phê duyệt |
| :--- | :--- | :--- |
| **ADG-1** | **Dung hòa ADR-008 (`bpmp-engine`) với AuthZEN 1.0 + OPA/OPAL** | Toàn bộ Gateway, BFF, ODS Microservices và `human-runtime` dùng **AuthZEN 1.0 PDP Router + OPA/OPAL Sidecar**. Vòng lặp commit Raft của `bpmp-engine` **không gọi network PDP**, giữ đánh giá cục bộ từ Signed Policy Snapshot (Phase 1–2) và tiến tới **OPA Wasm** (Phase 3+ qua `crates/bpmp-adapter-wasmtime`) biên dịch từ cùng mã Rego với timestamp/epoch bơm tất định. |
| **ADG-2** | **Chuẩn hóa `tenant_id`** | Toàn bộ 13 PostgreSQL DB chuẩn hóa cột `tenant_id UUID NOT NULL` + Composite PK/FK `(tenant_id, ...)`. Cột `tenant.code` chuẩn hóa slug bất biến `^[a-z0-9][a-z0-9_-]{2,30}$` (≤ 31 ký tự) cho URN và Candidate Group prefix (`grp:{tenant_code}:...`). |
| **ADG-3** | **Di trú Canonical Naming không gián đoạn** | Áp dụng **Dual-Alias Transition Window** (`legacy_to_canonical_permission_map`) trong 1 chu kỳ release kèm metric `authz_deprecated_permission_total` trước khi contract/gỡ quyền cũ. |
| **ADG-4** | **`SignedActorContext` → `Txn-Token` + RFC 8693 + SPIFFE** | Thêm cộng tính `ACTOR_PROOF_TYPE_TXN_TOKEN` trong `contracts/proto/bpmp/authorization/v1/authorization.proto` (pass `buf breaking`). `go/platform/authz` hỗ trợ dual-verify (`Txn-Token` ưu tiên, fallback `X-BPMP-Signed-Actor-Context` trong giai đoạn chuyển đổi). Lộ trình nâng cấp mTLS tĩnh sang SPIFFE/SPIRE. |
| **ADG-5** | **Org Hierarchy: `org_unit_closure`** | Giữ Adjacency List (`parent_unit_id`) có composite FK `(tenant_id, parent_unit_id)` + bảng `org_unit_closure(tenant_id, ancestor_id, descendant_id, depth)` cập nhật đồng bộ trong cùng transaction tại `authz-app`, bỏ CTE đệ quy khi resolve scope và nới giới hạn cứng 4 cấp. |
| **ADG-6** | **Hạ tầng đầy đủ OPA + OPAL + Debezium & OpenFGA** | Dựng đầy đủ cụm **OPA + OPAL + Debezium** trong `platform/local/compose.infrastructure.yaml` và Helm từ **Phase 2**, và kích hoạt **OpenFGA** phía sau AuthZEN Router cho các miền đồ thị chia sẻ sâu (`document-adapter`, `case-service`) ở **Phase 3**. |

---

## 2. Kết Quả Kiểm Toán Hiện Trạng & 10 Lỗ Hổng P0/P1 Đã Xác Minh

| ID | Mức độ | Vị trí mã nguồn | Vấn đề đã xác minh |
| :--- | :---: | :--- | :--- |
| **P0-1** | **CRITICAL** | `apps/go/api-gateway/internal/gateway/runtime_v1.go:78-138`, `cmd/api-gateway/main.go:364` | 3 route `POST /v1/runtime/messages/correlate`, `GET /v1/management/incidents`, `POST /v1/management/incidents/{incidentId}/resolve` mở công khai không AuthN, không AuthZ, không CSRF, không Rate-Limit. |
| **P0-2** | **CRITICAL** | `apps/go/api-gateway/internal/gateway/engine_management.go` | 8 endpoint quản trị Engine (batch ops, migrate, signal broadcast, timers) không kiểm tra capability và không truyền `ActorProof`. |
| **P0-3** | **CRITICAL** | `apps/rust/authz-control-plane/crates/authz-server/src/handlers/admin/{rbac.rs,tenant.rs}` | `create_role`, `create_permission` và toàn bộ CRUD tenant không kiểm tra capability hay ranh giới tenant. |
| **P0-4** | **CRITICAL** | `apps/rust/authz-control-plane/crates/authz-server/src/middleware/service_auth.rs:62-110` | S2S JWT tin `header.alg`, bỏ qua `iss`, không ràng buộc `kid → workload`, gọi `reqwest::get(jwks_url)` đồng bộ mỗi request. |
| **P0-5** | **HIGH** | `go/platform/odsruntime/actorproof.go` | `LoadActorVerifier` mặc định **fail-open** (trả về `nil`) khi `keyPath == ""` ngoài `BPMP_ENV=production`. |
| **P0-6** | **HIGH** | `document-adapter/httpapi/templates.go`, `integration-hub/httpapi/datatransform.go`, `master-data-service/httpapi/governance.go`, `human-runtime/humangrpc/server.go:295`, `authoring-service/projects_profiles.go:712` | Các sub-handler backend bỏ qua kiểm tra capability (`GetCase` chỉ AuthN, `ResolveKeywordProfile` bỏ qua PEP, templates/datatransform/mdm-governance không check capability). |
| **P0-7** | **HIGH** | `apps/web/ods-shell/src/navigation.ts:62-79`, `apps/web/case-mfe/src/ServiceIntakeCatalog.tsx:60-73`, `api-gateway/internal/gateway/oidc.go:459-471` | `/auth/session` âm thầm trả `200 OK` thiếu `capabilities` khi `issueActorContext` lỗi; `ods-shell` & `case-mfe` fail-open khi `capabilities === undefined` và hardcode bypass `ADMIN`/`SUPER_ADMIN`. |
| **P0-8** | **HIGH** | `authz-app/migrations/001_organization.sql:49-59`, `pg_unit_of_work.rs:34-37`, `pg_organization_repo.rs:95-136` | Chỉ 2/203 bảng bật `ENABLE RLS`, 0/203 có `FORCE RLS`, chạy bằng owner/SUPERUSER; `PgUnitOfWork` không `SET LOCAL app.current_tenant`; `ON CONFLICT (id)` thiếu guard `tenant_id`. |
| **P0-9** | **HIGH** | `notification_proxy.go`, `projection-service/application/export.go:116-205`, `authz-server/handlers/admin/catalog.rs:701` | Lệch capability Gateway vs `notification-service`; thiếu mapping `actorContextAudience` cho 6 nhóm route; `RunExportWorker` bị TOCTOU; write-side `revoke_epoch: 0`. |
| **P0-10** | **MEDIUM-HIGH** | 8 bảng audit (`authz-db`, `document-adapter`, `integration-hub`) & 203 bảng DB | 0/203 bảng có `BEFORE TRUNCATE` trigger; 8 bảng audit thiếu cả trigger `BEFORE UPDATE OR DELETE`. |

---

## 3. Lộ Trình Chi Tiết 5 Giai Đoạn (Phase 0 → Phase 4)

### Phase 0 — Vá Lỗ Hổng Bảo Mật P0/P1 & Lưới An Toàn CI (Tuần 1–2)
- **WP0.1 (`api-gateway`):**
  - Bọc AuthN + CSRF + Rate-Limit + Capability check cho `runtime_v1.go` (gắn trên `Handler` thay vì mux độc lập) và `engine_management.go` + `governance.go`.
  - Bổ sung `actorContextAudience` & `contextAudienceRequired` cho `/v1/engine/*`, `/v1/document-templates*`, `/v1/data-transform/*`, `/v1/admin/data-transform/*`, `/v1/allocations*`, `/v1/decisions*`.
  - Sửa double-auth trong `case_proxy.go`, trích capabilities từ pre-signed `SignedActorContext` trong `auth.go`, fail-closed `503` trong `oidc.go:getBrowserSession` khi `issueActorContext` lỗi, thêm cơ chế cache + refresh JWKS theo TTL và khi gặp `kid` mới.
  - Đồng bộ capability với `notification-service`.
- **WP0.2 (`authz-server` & `authz-app`):**
  - Thêm kiểm tra capability bắt buộc trên `admin/rbac.rs` và `admin/tenant.rs`.
  - Hardening `middleware/service_auth.rs`: allowlist `alg` (`EdDSA`/`RS256`/`ES256`), kiểm `iss`/`aud`, cache JWKS có TTL, ràng buộc `kid → workload_id`.
  - Sửa `PgUnitOfWork::begin()` gọi `SET LOCAL app.current_tenant` (và đồng bộ tên biến `app.tenant_id` / `app.current_tenant` trong migration) + sửa `ON CONFLICT` tại `pg_organization_repo.rs`.
- **WP0.3 (Go Microservices & `odsruntime`):**
  - Chuyển `go/platform/odsruntime/actorproof.go` sang **fail-closed mặc định** (yêu cầu `keyPath` luôn hợp lệ khi khởi chạy runtime; chỉ bypass qua helper dành riêng cho unit test).
  - Thêm backend capability checks cho `document-adapter/httpapi/templates.go`, `integration-hub/httpapi/datatransform.go`, `master-data-service/httpapi/governance.go`, `human-runtime` (`GetCase` + đồng bộ `task.bulk`), `authoring-service` (`ResolveKeywordProfile`).
  - Đồng bộ capability trong `notification-service/httpapi/handler.go`.
  - Vá TOCTOU trong `projection-service/internal/application/export.go`: kiểm tra lại `query_actor_revoke_epochs` trước khi thực thi truy vấn export.
- **WP0.4 (Frontend Fail-Closed & Audit Hotfix Triggers):**
  - Gỡ `ADMIN_ROLE_SET` bypass và fail-open `grantedCapabilities === undefined` tại `apps/web/ods-shell/src/navigation.ts` và `apps/web/case-mfe/src/ServiceIntakeCatalog.tsx`.
  - Bổ sung SQL migrations gắn `BEFORE UPDATE OR DELETE` cho 8 bảng audit đang hở và `BEFORE TRUNCATE ... FOR EACH STATEMENT` cho toàn bộ bảng audit hiện hành.
- **WP0.5 (CI Safety Net):**
  - Mở rộng `apps/go/api-gateway/internal/apidocs/handler_test.go` kiểm tra phủ mọi route đã đăng ký trên mux.
  - Mở rộng `db/scripts/verify-schema.sh` ra cả 13 services (kiểm tra trigger `TRUNCATE`, trigger `UPDATE/DELETE` audit, không phát sinh cột `tenant_id` mới sai chuẩn) và gắn vào `.github/workflows/ods-foundation.yml`.

### Phase 1 — Nền Móng Chuẩn Hóa Đặt Tên, GitOps Catalog, PostgreSQL `FORCE RLS` & Portal BFF/SDK (Tuần 3–6)
- **WP1.1 — Canonical Naming Taxonomy & CI Policy Linter:**
  - `contracts/authz/taxonomy.schema.json` + CLI `tools/authz-lint/` cưỡng chế: Regex URN / `{domain}:{resource}:{verb}` / `cap:{mfe}:{module}:{action}` / `sys:role:*` / `tnt:*:role:*` / `grp:{tenant}:*`, 5 nhóm động từ chuẩn, 4 luật Wildcard Governance (cấm mid-segment glob, cấm `*` trong `ALLOW` của Custom Role & Service Account), OpenAPI shadow-API check, cross-check `mfe-capability-manifest.yaml` ↔ Backend Catalog.
- **WP1.2 — GitOps Manifests & Dual-Alias Transition:**
  - Tạo/chuẩn hóa `authz-manifest.yaml` cho toàn bộ 15 backend services và `mfe-capability-manifest.yaml` cho `ods-shell` + 8 Remote MFEs.
  - Bảng ánh xạ `legacy_to_canonical_map` kèm metric `authz_deprecated_permission_total` + GitOps reconciler idempotent upsert.
- **WP1.3 — PostgreSQL `tenant_id UUID` + Composite FK + Tách DB Role + `FORCE RLS`:**
  - Chuẩn hóa `tenant_id UUID NOT NULL` trên 8 DB (`TEXT` & mixed `TEXT/UUID`), bổ sung `tenant_id` cho 10 bảng con `authz-db` + 2 bảng inbox, chuyển PK/FK sang Composite `(tenant_id, id)`.
  - Tách `<svc>_migrator` (table owner) khỏi `<svc>_app` (`NOINHERIT NOSUPERUSER NOBYPASSRLS`) trong `init-logical-dbs.sql`, Compose, CI và Helm.
  - Xây dựng `go/platform/pgtenant` & `crates/bpmp-pg-tenant` (`SELECT set_config('app.current_tenant', $1, true)`), bật `ENABLE + FORCE ROW LEVEL SECURITY` + policy `USING`/`WITH CHECK` trên toàn bộ bảng tenant của cả 13 DB.
- **WP1.4 — Portal BFF Dynamic Capability Manifest, `@platform/authz-sdk` & Tenant Switcher:**
  - BFF `GET /bff/session/manifest` tính `Plan Entitlements ∩ Feature Flags ∩ Effective Perms` trả manifest chuẩn kèm `authz_epoch`, `ttl_seconds`, `ui_hints`; `GET /bff/session/tenants` & `POST /bff/session/switch-tenant` xử lý đổi tenant tường minh & `409 tenant_selection_required`.
  - Tạo package singleton `@platform/authz-sdk` chia sẻ qua Module Federation (`useAuthz`, `can`, `<Can>`, `<RequireCapability>`, `switchTenant`, `refreshManifest`), tích hợp `@ods/call-api` bắt `401` & `X-Authz-Epoch-Stale`.
  - Gắn `<Can>` guards cho toàn bộ tabs/actions trên 8 Remote MFEs, xóa `fetch("/auth/session")` trực tiếp ở `task-mfe`, loại bỏ `apps/rust/authz-control-plane/frontend/{react,angular}-prototype`.

### Phase 2 — AuthZEN 1.0 PDP + OPA/OPAL (Full Local/Staging Infra), `Txn-Token`/RFC 8693, Closure Table & ODS Filtering (Tuần 7–11)
- **WP2.1 — AuthZEN 1.0 PDP Router + Cụm OPA/OPAL/Debezium:**
  - Dựng đầy đủ cụm **OPA + OPAL Server/Client + Debezium Connect** trong `platform/local/compose.infrastructure.yaml` và Helm charts.
  - Triển khai **AuthZEN 1.0 PDP Router** (`POST /access/v1/evaluation`, `/access/v1/evaluations` với 3 ngữ nghĩa), phân tách transport error (Fail-Closed) vs `HTTP 200 {"decision": false}`.
  - Chuẩn hóa System Role Templates vs Tenant Custom Roles + Tenant Permission Boundary + Static Wildcard Expansion UI; loại bỏ hoàn toàn `WITH RECURSIVE role_tree` trong SQL.
- **WP2.2 — `org_unit_closure` (Adjacency List + Closure Table) trong `authz-app`:**
  - Bổ sung `org_unit_closure(tenant_id, ancestor_id, descendant_id, depth)` + composite FK + đồng bộ nguyên tử trong transaction; backfill từ `org_node`; chuyển API & OPAL sync đọc từ Closure Table; gỡ truy vấn chéo schema `authz_app.org_node`.
- **WP2.3 — Transaction Token Service (TTS), RFC 8693 Delegation & SPIFFE/mTLS:**
  - TTS phát hành `Txn-Token` (`typ: "txntoken+jwt"`, header `Txn-Token`, TTL 60–180s, `txn`/`sub`/`req_wl`/`scope`/`act`/`tctx`/`rctx`) + RFC 8693 Token Exchange (`actor_token`, `may_act`, progressive downscoping).
  - Bổ sung `ACTOR_PROOF_TYPE_TXN_TOKEN` (additive v1) trong `authorization.proto`, thư viện `go/platform/authz` dual-verify, bật mTLS bắt buộc cho `cockpit-gateway`, tích hợp SPIFFE/SPIRE SVID.
- **WP2.4 — OPA Partial Evaluation (`SQL WHERE` + Default-Deny Column Masking):**
  - Thư viện `go/platform/opafilter` gọi `/v1/compile/...` xử lý 3 trạng thái (Conditional Allow / Unconditional Allow / Unconditional Deny) + Default-Deny Masking (`***REDACTED***`, mở khóa chỉ khi có `*:reveal_pii`) cho `projection-service`, `case-service`, `human-runtime`, `master-data-service`, `notification-service`.
- **WP2.5 — Gỡ bỏ 5-Layer Legacy PDP:**
  - Chuyển `authz-app` sang AuthZEN/OPA; xóa `crates/authz-engine` (4.136 LOC), `authz-sdk`, `/authz/v1/{check,filter,explain,query}`.

### Phase 3 — BPMP TBAC, SSoD/DSoD/DBoD, Task Elevation & OpenFGA (Tuần 12–15)
- **WP3.1 — Máy trạng thái User Task & TBAC 2 Tầng (`human-runtime`):**
  - Tách riêng `read`, `claim`, `unclaim`, `assign`, `delegate`, `resolve`, `complete`, `escalate`; chuẩn hóa Candidate Group `grp:{tenant_code}:...` tách biệt hoàn toàn với `Roles`; đánh giá 2 tầng (`PROCESS_DEFINITION` + `USER_TASK` properties); batch via AuthZEN `/access/v1/evaluations`.
- **WP3.2 — SSoD, DSoD & DBoD:**
  - Static SoD tại `authz-server`/OPA; Dynamic SoD & DBoD lưu `disallowed_task_completers`/`disallowed_users`/`disallowed_groups` và chặn cả tại `claim`/`complete` lẫn kiểm tra `target_assignee` ở `assign`/`delegate` (`DSOD_DELEGATION_BLOCKED`).
- **WP3.3 — Task Elevation sang ODS & SLA Auto-Unclaim:**
  - Nâng quyền tạm thời ODS thông qua `tctx.active_task_id` chỉ khi task đang `CLAIMED` bởi đúng `sub`; hủy tức thì khi `complete`/`unclaim`/`cancel`; Timer Boundary Event tính từ `claimed_at` tự động `unclaim`/chuyển `ESCALATED`.
- **WP3.4 — `bpmp-engine` (ADR-008) & Kích hoạt OpenFGA:**
  - Nâng cấp `bpmp-engine` hỗ trợ `ACTOR_PROOF_TYPE_TXN_TOKEN` + canonical taxonomy (đánh giá cục bộ tất định, thực nghiệm/cutover OPA Wasm qua `crates/bpmp-adapter-wasmtime`).
  - Dựng **OpenFGA** trong Compose/Helm phía sau AuthZEN Router và tích hợp cho đồ thị chia sẻ đối tượng sâu của `document-adapter` và `case-service`.

### Phase 4 — Zookie, Tamper-Evident Audit + WORM, Break-Glass & Ma Trận 8 Kiểm Thử CI (Tuần 16–19)
- **WP4.1 — Đồng bộ Nhất quán 3 Lớp & Cô lập Non-SQL:**
  - Hoàn thiện Outbox + Debezium CDC → Kafka → OPAL + thu hồi write-side cho toàn bộ services (đóng `revoke_epoch: 0`).
  - `tenants.authz_epoch` + Redis + SSE `authz.epoch.changed` + header `X-Authz-Epoch-Stale: true`.
  - Giao thức `Zookie` chống lỗi *New Enemy* cho tài nguyên trọng yếu.
  - Hardening Redis (AUTH/TLS/ACLs + tenant index), Kafka (SASL/mTLS/ACLs), S3/Document inbox key, và re-authorization trong mọi background worker.
- **WP4.2 — `audit.audit_events` Tamper-Evident & WORM:**
  - Schema `audit` sở hữu bởi `audit_owner NOLOGIN`, phân vùng theo tháng `PARTITION BY RANGE (occurred_at)` tự động gắn `FORCE RLS` + Row Trigger `UPDATE/DELETE` + Statement Trigger `BEFORE TRUNCATE ... ENABLE ALWAYS`, hàm `audit.append_event` với `pg_advisory_xact_lock` + chuỗi băm SHA-256 (`prev_hash`/`row_hash`) + `impersonator_id`, hàm `audit.verify_chain()`, bật `pgaudit` và job neo head hash lên **S3 Object Lock (Compliance)**.
- **WP4.3 — Break-Glass & Cross-Tenant Support Delegation:**
  - `is_platform_staff = true` tách khỏi `tenant_memberships`, bắt buộc FIDO2/WebAuthn, phiên JIT gắn `support_ticket_id` + TTL 30–60p + phê duyệt Tenant Admin, đúc token RFC 8693 Delegation (`sub` + `act.sub` + `tctx.impersonation_ticket_id`), ghi minh bạch hai phía vào `audit.audit_events` của tenant khách hàng.
- **WP4.4 — Ma trận 8 Kiểm thử Cô lập Multi-Tenant Tự động trong CI & Helm/GitOps:**
  - Tự động hóa đủ 8 nhóm test phủ định trong GitHub Actions (chạy với role `app_runtime NOBYPASSRLS`): (1) Cross-Tenant BOLA/IDOR, (2) API3/API5 Column Masking & BFLA, (3) `pg_class`/`pg_policies` RLS & Partition Coverage, (4) `pg_roles` `rolsuper=false & rolbypassrls=false`, (5) PgBouncer 200 concurrent pool leakage, (6) Non-SQL Redis/S3/Background job, (7) DSoD & Task Elevation, (8) Audit `UPDATE/DELETE/TRUNCATE` & concurrent `verify_chain()`.
  - Hoàn thiện Helm charts + hardened `securityContext` cho `bpmp-engine` và 12 backend services còn lại, bổ sung `cargo audit`, `govulncheck`, Trivy.

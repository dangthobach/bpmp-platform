# Project structure hiện đại cho BPMP MFE + Microservice

## Mục lục
1. Monorepo tổng thể
2. Frontend workspace
3. Service Go
4. Service Rust
5. Service Java/Spring
6. Contracts
7. Quy tắc phụ thuộc

## 1. Monorepo tổng thể
Dùng monorepo cho contracts + frontend + service để thay đổi liên service nằm trong một PR. Cache build theo hash (Turborepo/Nx cho JS; Bazel/Gradle build cache nếu đã dùng).

```
bpmp-workspace/
├─ contracts/                 # nguồn sự thật duy nhất
│  ├─ openapi/<svc>.yaml
│  ├─ proto/<domain>/v1/*.proto
│  ├─ asyncapi/<domain>.yaml  # event
│  └─ json-schema/            # form, config, WIR metadata phía UI
├─ apps/                      # frontend deployable
│  ├─ shell/                  # host Module Federation
│  ├─ mfe-<domain>/           # remote, deploy độc lập
│  └─ bff-<ui>/               # Backend-for-Frontend (gom round-trip)
├─ packages/                  # thư viện dùng chung (frontend)
│  ├─ ui/                     # design system + headless components
│  ├─ tokens/                 # design tokens (CSS variables)
│  ├─ api-client/             # sinh từ contracts, kèm Result type
│  ├─ app-kit/                # auth, i18n, telemetry, error boundary, event bus
│  └─ config-{eslint,ts,vite}/
├─ services/                  # backend deployable
│  ├─ <name>-svc/             # mỗi thư mục là một repo con độc lập về build
├─ platform/                  # IaC, Helm/Kustomize, pipeline, observability
├─ docs/{adr,runbooks,architecture}/
└─ tools/                     # codegen, scaffold, lint rules
```

## 2. Frontend workspace
- `pnpm` workspaces + Turborepo (hoặc Nx). TypeScript `strict`, `noUncheckedIndexedAccess`, `exactOptionalPropertyTypes`.
- Mỗi remote tổ chức theo **feature slice**, không theo loại file:
```
apps/mfe-cases/src/
├─ app/            # entry, providers, route table export
├─ features/<feature>/
│  ├─ api/         # query/mutation hooks (dùng api-client)
│  ├─ model/       # state machine, selector, schema (zod/valibot)
│  ├─ ui/          # component riêng của feature
│  └─ index.ts     # public API — chỉ export những gì remote khác được dùng
├─ shared/         # chỉ code nội bộ remote (nếu dùng chung → lên packages/)
└─ bootstrap.tsx
```
- Quy tắc import một chiều: `app → features → shared`; feature không import feature khác trực tiếp (đi qua event bus/route/contract). Enforce bằng `eslint-plugin-boundaries` hoặc Nx module boundaries.

## 3. Service Go (hexagonal gọn)
```
services/human-runtime-svc/
├─ cmd/server/main.go        # wiring thuần, không logic
├─ internal/
│  ├─ domain/                # entity, value object, domain error — không import framework
│  ├─ app/                   # use case (command/query handler), port (interface) do app định nghĩa
│  ├─ adapters/
│  │  ├─ httpapi/ grpcapi/   # transport
│  │  ├─ postgres/           # repo (pgx + sqlc)
│  │  ├─ kafka/              # producer/consumer, outbox relay
│  │  └─ engineclient/       # anti-corruption layer tới BPMP engine
│  └─ platform/              # config, logging, tracing, health
├─ migrations/               # goose/atlas, forward-only
└─ Makefile / Taskfile
```
Interface khai báo ở phía **consumer** (package `app`), adapter chỉ implement.

## 4. Service Rust
Cargo workspace nhiều crate nhỏ để biên dịch song song và ép ranh giới bằng compiler:
```
crates/
├─ <svc>-domain/     # thuần, không async runtime
├─ <svc>-app/        # use case + trait port
├─ <svc>-adapters/   # axum/tonic, sqlx, rdkafka
└─ <svc>-bin/        # wiring
```
Lỗi: `thiserror` cho lib, `anyhow` chỉ ở `bin`. Bật `#![forbid(unsafe_code)]` mặc định; ngoại lệ đặt trong crate riêng có lý do trong ADR.

## 5. Service Java/Spring
Spring Boot 3.x/4 + Java 21 trở lên. Dùng **package-by-feature** + Spring Modulith (hoặc ArchUnit) để kiểm tra ranh giới module:
```
com.vpbank.<svc>/
├─ <feature>/
│  ├─ domain/        # record, sealed interface, domain service
│  ├─ application/   # use case, port
│  ├─ infrastructure/# jpa/jdbc, kafka, http client
│  └─ web/           # controller, DTO mapper
└─ platform/         # config chung, security, observability
```
Virtual threads cho I/O-bound; không chặn trong `synchronized` dài (pinning) — dùng `ReentrantLock`/structured concurrency.

## 6. Contracts
- Phiên bản hoá trong đường dẫn (`/v1`) hoặc package (`bpmp.cases.v1`); breaking change → `v2` chạy song song.
- CI chạy breaking-change detector (`buf breaking`, `oasdiff`, AsyncAPI diff). Sinh code vào thư mục `gen/` không sửa tay, có header "DO NOT EDIT".
- Consumer-driven contract test (Pact hoặc schema-based) cho tích hợp HTTP/event quan trọng.

## 7. Quy tắc phụ thuộc
- `domain` ← `app` ← `adapters` ← `bin`. Mũi tên ngược là lỗi build/lint.
- Service không import code của service khác; chỉ import `contracts/gen` và thư viện hạ tầng trung lập.
- `packages/ui` không biết business; `packages/app-kit` không biết domain cụ thể.

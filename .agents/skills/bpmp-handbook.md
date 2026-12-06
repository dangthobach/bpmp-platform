# Cẩm nang kỹ thuật BPMP — Microfrontend & Microservice

> Bản gộp toàn bộ tài liệu. Các đường dẫn `references/...` trỏ tới mục tương ứng bên dưới cùng tên.


---


## BPMP MFE + Microservice Blueprint

> **Phạm vi áp dụng:** Tài liệu điều phối (hub) cho mọi việc xây dựng microfrontend + microservice gắn với BPMP Platform — định hình bounded context, ranh giới service, project structure monorepo hiện đại, convention code (Java/Spring, Go, Rust, TypeScript/React), Definition of Done. Đọc tài liệu này ĐẦU TIÊN khi người dùng nhắc đến bpmp, microfrontend, microservice, shell/remote, cockpit UI, human-runtime, gateway, projection service, cấu trúc dự án, convention, code review, hoặc muốn scaffold/triển khai một service/module mới, kể cả khi họ không nói rõ "kiến trúc". Tài liệu này chỉ đường sang các tài liệu chuyên sâu còn lại trong bộ.

Tài liệu này là "bản đồ": nó cho Claude biết hệ thống trông như thế nào, đặt code ở đâu, và khi nào phải mở tài liệu chuyên sâu nào. Mục tiêu cuối: mỗi service/module sinh ra **độc lập triển khai, thay thế được, nhanh, và không làm hỏng trải nghiệm người dùng khi có lỗi**.

### 1. Bối cảnh BPMP cần nắm
- BA mô hình BPMN/DMN/CMMN → Rust compiler biên dịch AOT thành WIR đã ký → Rust Engine là nơi duy nhất thực thi (Raft + RocksDB giữ trạng thái authoritative).
- Kafka/Redpanda chỉ chở **integration event sau commit**; PostgreSQL phục vụ read model/bounded context; Go cho gateway, human-runtime, projection; React 19 cho cockpit UI.
- Hệ quả thiết kế: service ngoài engine **không bao giờ** ghi trực tiếp vào state của engine. Chúng gửi command qua API của engine và nhận kết quả qua event/projection. Đây là lý do cần contract-first và anti-corruption layer (xem `microservice-loose-coupling`).
- Nếu repo thực tế khác mô tả này (đổi tên service, pivot sang shadow/verification…), đọc repo/README trước và ưu tiên thực tế.

### 2. Quy trình làm việc (áp dụng cho mọi yêu cầu)
1. **Xác định loại thay đổi**: UI module (remote) / service backend / contract / hạ tầng chung.
2. **Chốt ranh giới trước khi code**: module này sở hữu dữ liệu nào? Ai là consumer? Contract nằm ở đâu? Nếu chưa trả lời được thì dừng và hỏi/đề xuất.
3. **Chọn tài liệu chuyên sâu** theo bảng dưới, đọc `index.md` của chúng trước khi viết code.
4. **Scaffold đúng cấu trúc** (xem `references/repo-structure.md`).
5. **Tự kiểm bằng Definition of Done** (mục 5) trước khi giao.

| Nhu cầu | Tài liệu |
|---|---|
| Tách service, contract, event, resilience, versioning | [microservice-loose-coupling](../microservice-loose-coupling/index.md) |
| Shell/remote, Module Federation, share dependency, component reuse | [microfrontend-react-platform](../microfrontend-react-platform/index.md) |
| Giao diện sạch, responsive, trạng thái loading/empty/error, bảng/form | [clean-responsive-ui](../clean-responsive-ui/index.md) |
| Không throw lung tung, không nuốt lỗi, lỗi → UX | [error-handling-no-exception](../error-handling-no-exception/index.md) |
| SQL, index, N+1, cache, giảm round-trip, bộ nhớ | [perf-db-network](../perf-db-network/index.md) |
| Import/export, bulk action, job dài, partial success | [batch-bulk-operations](../batch-bulk-operations/index.md) |
| Chọn design pattern / thuật toán cho bài toán cụ thể | [patterns-algorithms-selection](../patterns-algorithms-selection/index.md) |

Nếu bạn còn dùng bộ tài liệu/skill cá nhân đã có (`clean-architecture-webapp`, `design-patterns-apply`, `common-lib-base`, `stream-batch-processing`, `memory-optimization`), dùng kèm: chúng giữ phần chi tiết đa ngôn ngữ; bộ này thêm lớp MFE/microservice/BPMP.

### 3. Nguyên tắc nền (đúng cho mọi ngôn ngữ)
- **Contract trước, code sau**: OpenAPI/Protobuf/AsyncAPI/JSON Schema nằm trong `contracts/`, sinh code client/server từ đó. Không viết DTO tay hai đầu.
- **Một service – một nguồn sự thật dữ liệu**: không chung database schema giữa service; chia sẻ qua API hoặc event.
- **Domain không biết framework**: logic nghiệp vụ là hàm/kiểu thuần, adapter mới chạm HTTP/DB/Kafka. Nhờ vậy test nhanh và thay công nghệ không đau.
- **Mặc định an toàn**: timeout mọi lời gọi ra ngoài, idempotency mọi command có side-effect, phân trang mọi danh sách, giới hạn kích thước mọi input.
- **Đo trước khi tối ưu, nhưng thiết kế để không phải tối ưu muộn**: thiết kế sẵn batch endpoint, keyset pagination, projection phục vụ UI — rẻ lúc đầu, đắt khi vá sau.
- **Tái sử dụng có kỷ luật**: chỉ gom thành thư viện chung khi đã có ≥ 2 nơi dùng *và* khái niệm ổn định; ưu tiên chia sẻ **contract + design token + headless component**, không chia sẻ domain model.

### 4. Convention (tóm tắt — chi tiết ở `references/conventions.md`)
- Commit: Conventional Commits; PR nhỏ, một mục đích; ADR cho quyết định kiến trúc (`docs/adr/NNNN-*.md`).
- Đặt tên: service `bpmp-<capability>-svc`, remote `mfe-<domain>`, package `@bpmp/<name>`, event `<domain>.<aggregate>.<past-tense-verb>.v1`.
- Công cụ bắt buộc trong CI: formatter + linter + type-check + test + contract-diff (breaking change detector). Lint là cổng chặn, không phải gợi ý.

### 5. Definition of Done (checklist tự kiểm)
- [ ] Contract đã cập nhật, không có breaking change (hoặc đã bump version + giữ tương thích)
- [ ] Mọi đường lỗi có kiểu lỗi tường minh và hiển thị được cho người dùng (không `catch` rỗng, không `unwrap`/panic ngoài khởi tạo)
- [ ] Không N+1, không `SELECT *`, không list không phân trang; đã `EXPLAIN` truy vấn mới
- [ ] Gọi ngoài có timeout + retry có giới hạn + idempotency
- [ ] UI có đủ 4 trạng thái (loading/empty/error/success), dùng được trên mobile, bàn phím, screen reader cơ bản
- [ ] Có test: domain (unit), adapter (integration/Testcontainers), contract, và ít nhất một luồng UI quan trọng
- [ ] Có log/metric/trace gắn correlation-id; không log dữ liệu nhạy cảm
- [ ] Bundle/size/latency nằm trong ngân sách (xem `perf-db-network`)

### 6. Khi yêu cầu mơ hồ
Đề xuất phương án mặc định + nêu giả định trong một đoạn ngắn, rồi làm; chỉ hỏi lại khi lựa chọn không thể đảo ngược (ranh giới dữ liệu, tên contract công khai).


### Convention theo ngôn ngữ

#### Mục lục
1. Chung
2. Java 21+/Spring
3. Go
4. Rust
5. TypeScript/React
6. API & event
7. Git & review

#### 1. Chung
- Tên nói rõ ý định; hàm làm một việc; hàm > 40 dòng hoặc > 3 mức lồng nhau thì tách.
- Không comment giải thích *cái gì* (code tự nói); comment *vì sao* và ràng buộc ẩn.
- Không magic number/string: hằng số có tên, cấu hình qua env/typed config, validate lúc khởi động (fail fast ở boot, không fail giữa request).
- Thời gian dùng UTC + ISO-8601; tiền dùng số nguyên đơn vị nhỏ nhất hoặc decimal, không float.
- ID: UUIDv7 (sắp theo thời gian → index B-tree thân thiện) trừ khi có lý do khác.

#### 2. Java 21+/Spring
- Format: Spotless (google-java-format hoặc palantir), lint: Error Prone + SpotBugs + Checkstyle tối thiểu.
- Dùng `record` cho DTO/value object, `sealed interface` cho kết quả/lỗi, pattern matching `switch` thay chuỗi `if instanceof`.
- Constructor injection duy nhất; không `@Autowired` field; không logic trong controller.
- `@Transactional` ở tầng application, ngắn, không gọi HTTP bên trong transaction.
- Không trả `null` từ API công khai: `Optional` cho "có thể vắng", kiểu `Result`/sealed cho "có thể lỗi nghiệp vụ".
- Entity JPA không ra khỏi tầng infrastructure; map sang record. Tắt `open-in-view`.
- Test: JUnit 5 + AssertJ + Testcontainers; ArchUnit/Modulith verify ranh giới.

#### 3. Go
- `gofmt`/`goimports`, `golangci-lint` (errcheck, staticcheck, govet, revive, gosec, errorlint, contextcheck, bodyclose).
- `context.Context` tham số đầu cho mọi hàm I/O; không lưu context trong struct.
- Lỗi là giá trị: wrap bằng `%w`, so sánh bằng `errors.Is/As`; không `panic` ngoài `main`/init; không bỏ qua lỗi bằng `_`.
- Interface nhỏ, đặt ở nơi dùng; trả về struct, nhận interface.
- Goroutine luôn có chủ sở hữu và đường dừng (`errgroup`, context cancel); không leak.
- Truy vấn: `sqlc` + `pgx`; không string-concat SQL.

#### 4. Rust
- `rustfmt`, `clippy -D warnings` với nhóm `clippy::pedantic` chọn lọc; `cargo deny` (license/advisory), `cargo audit`.
- Cấm `unwrap()/expect()/panic!/indexing` trong code production: bật lint `clippy::unwrap_used`, `clippy::expect_used`, `clippy::panic`, `clippy::indexing_slicing` ở mức deny (cho phép trong test).
- Kiểu newtype cho ID/đơn vị; `#[non_exhaustive]` cho enum lỗi công khai.
- Tránh `clone()` để "vượt" borrow checker; dùng `Arc`/`Cow`/tham chiếu có chủ đích.

#### 5. TypeScript/React
- Biome hoặc ESLint (flat config) + Prettier; `eslint-plugin-react-hooks` (đã gồm luật của React Compiler), `typescript-eslint` strict.
- Không `any`; dữ liệu ngoài biên (API, localStorage, postMessage) parse qua schema (zod/valibot) rồi mới vào domain.
- Component: hàm thuần, props nhỏ, composition thay vì cờ boolean chồng chéo; không `useEffect` để đồng bộ state suy ra được.
- Server state = TanStack Query; client state tối thiểu (URL là state nếu chia sẻ được); form = React Hook Form/Actions + schema.
- Tên file: `kebab-case`; component `PascalCase`; hook `useXxx`; export có tên (tránh default export, trừ module được federation expose).

#### 6. API & event
- REST: danh từ số nhiều, `GET` an toàn/idempotent, `PUT`/`DELETE` idempotent, `POST` kèm `Idempotency-Key` khi tạo tài nguyên/chạy lệnh.
- Lỗi: RFC 9457 `application/problem+json` với `type`, `title`, `status`, `detail`, `code`, `traceId`, `errors[]` (xem `error-handling-no-exception`).
- Phân trang: keyset (`cursor`, `limit` ≤ 200), kèm `nextCursor`; không `offset` lớn.
- Event: envelope CloudEvents (`id`, `source`, `type`, `time`, `subject`, `dataschema`), payload là *fact đã xảy ra*, thêm field tương thích ngược.

#### 7. Git & review
- Branch ngắn hạn, trunk-based; feature flag cho tính năng chưa xong.
- PR ≤ ~400 dòng thay đổi logic; mô tả: vấn đề → giải pháp → rủi ro → cách kiểm.
- Reviewer kiểm theo Definition of Done trong `bpmp-mfe-blueprint/index.md`.


### Project structure hiện đại cho BPMP MFE + Microservice

#### Mục lục
1. Monorepo tổng thể
2. Frontend workspace
3. Service Go
4. Service Rust
5. Service Java/Spring
6. Contracts
7. Quy tắc phụ thuộc

#### 1. Monorepo tổng thể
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

#### 2. Frontend workspace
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

#### 3. Service Go (hexagonal gọn)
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

#### 4. Service Rust
Cargo workspace nhiều crate nhỏ để biên dịch song song và ép ranh giới bằng compiler:
```
crates/
├─ <svc>-domain/     # thuần, không async runtime
├─ <svc>-app/        # use case + trait port
├─ <svc>-adapters/   # axum/tonic, sqlx, rdkafka
└─ <svc>-bin/        # wiring
```
Lỗi: `thiserror` cho lib, `anyhow` chỉ ở `bin`. Bật `#![forbid(unsafe_code)]` mặc định; ngoại lệ đặt trong crate riêng có lý do trong ADR.

#### 5. Service Java/Spring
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

#### 6. Contracts
- Phiên bản hoá trong đường dẫn (`/v1`) hoặc package (`bpmp.cases.v1`); breaking change → `v2` chạy song song.
- CI chạy breaking-change detector (`buf breaking`, `oasdiff`, AsyncAPI diff). Sinh code vào thư mục `gen/` không sửa tay, có header "DO NOT EDIT".
- Consumer-driven contract test (Pact hoặc schema-based) cho tích hợp HTTP/event quan trọng.

#### 7. Quy tắc phụ thuộc
- `domain` ← `app` ← `adapters` ← `bin`. Mũi tên ngược là lỗi build/lint.
- Service không import code của service khác; chỉ import `contracts/gen` và thư viện hạ tầng trung lập.
- `packages/ui` không biết business; `packages/app-kit` không biết domain cụ thể.


---


## Microservice Loose Coupling

> **Phạm vi áp dụng:** Thiết kế và triển khai microservice loose coupling quanh BPMP Platform — contract-first (OpenAPI/Protobuf/AsyncAPI), transactional outbox/inbox, idempotency, saga, anti-corruption layer tới workflow engine, versioning tương thích ngược, resilience (timeout, retry jitter, circuit breaker, bulkhead), consumer-driven contract test. Áp dụng mỗi khi người dùng nói về tách service, ranh giới service, giao tiếp giữa service, Kafka event, REST/gRPC API, tích hợp S2S, gateway, projection, "loose couple", "coupling", "service mới", hoặc nhờ review kiến trúc backend — kể cả khi họ chỉ hỏi "nên gọi service kia thế nào".

Coupling xuất hiện ở bốn chỗ: **dữ liệu** (chung DB), **thời gian** (gọi đồng bộ dây chuyền), **kiểu** (chung class/DTO), **triển khai** (phải deploy cùng nhau). Tài liệu này triệt từng loại.

### 1. Chọn kiểu giao tiếp (quyết định đầu tiên)
| Tình huống | Chọn | Lý do |
|---|---|---|
| Cần câu trả lời ngay để tiếp tục (query) | HTTP/gRPC đồng bộ + timeout + cache | Đơn giản; nhưng chỉ 1 hop, tránh chuỗi gọi |
| Thông báo "việc đã xảy ra" | Event (Kafka) qua outbox | Tách thời gian; consumer tự quyết |
| Lệnh có side-effect, có thể lâu | Command → `202 Accepted` + job/event kết quả | Không giữ kết nối; xem `batch-bulk-operations` |
| UI cần dữ liệu ghép từ nhiều service | Projection/read model hoặc BFF | Không để UI gọi N service (xem `perf-db-network`) |
| Cần nhất quán nhiều service | Saga (choreography nếu ≤ 3 bước đơn giản, orchestration khi nhiều nhánh/bù trừ) | Không dùng 2PC |

Quy tắc: **tối đa 1 hop đồng bộ trong đường găng của request người dùng**. Hai hop trở lên → cân nhắc projection hoặc event.

### 2. Contract-first
1. Viết contract trong `contracts/` (OpenAPI cho REST, `.proto` cho gRPC, AsyncAPI cho event).
2. Sinh server stub/client/DTO từ contract; code tay chỉ nằm ở handler và adapter.
3. CI chạy breaking-change check. Quy tắc tương thích: *thêm* field tuỳ chọn = ok; *đổi nghĩa/xoá/đổi kiểu/siết validation* = breaking → `v2` song song, có kế hoạch tắt `v1`.
4. Consumer tolerant reader: bỏ qua field lạ, không crash khi enum có giá trị mới (có nhánh `UNKNOWN`).
5. Contract test từ phía consumer (Pact hoặc schema-diff) cho mọi tích hợp công khai.

### 3. Dữ liệu: mỗi service sở hữu dữ liệu của mình
- Cấm truy cập DB của service khác (kể cả read-only qua view). Cần dữ liệu → API hoặc nhận event dựng **bản sao cục bộ chỉ chứa field mình cần** (local replica / projection).
- Tham chiếu chéo service bằng ID + snapshot tối thiểu (tên hiển thị), không FK xuyên service.
- Migration forward-only, tương thích hai phiên bản (expand → migrate → contract) để deploy không cần downtime.

### 4. Outbox / Inbox / Idempotency (bộ ba bắt buộc cho event)
- **Outbox**: ghi state + bản ghi event cùng một transaction local; relay (poller hoặc CDC/Debezium) đẩy lên Kafka. Không bao giờ "ghi DB rồi publish" trong hai bước rời.
- **Inbox/dedup**: consumer ghi `(consumer, event_id)` vào bảng dedup cùng transaction với xử lý → xử lý lại cùng event vô hại (at-least-once + idempotent = hiệu quả exactly-once).
- **Idempotency-Key** cho mọi command HTTP có side-effect: lưu `(key, hash(request), response)` TTL 24h; cùng key khác body → 422.
- Key partition Kafka = aggregate id để giữ thứ tự theo thực thể.
- Poison message: retry có backoff → dead-letter topic kèm lý do + cách replay; alert theo độ sâu DLQ.

Chi tiết cài đặt theo ngôn ngữ và sơ đồ: `references/messaging-and-resilience.md`.

### 5. Anti-Corruption Layer với BPMP engine và hệ thống ngoài
- Mọi lời gọi engine/hệ thống legacy đi qua **một adapter** (`engineclient/`) dịch mô hình ngoài ↔ ngôn ngữ domain của service. Domain không import kiểu của engine.
- Adapter chịu trách nhiệm: map lỗi sang kiểu lỗi domain, timeout, retry an toàn (chỉ với thao tác idempotent), circuit breaker, ghi metric theo upstream.
- Khi engine/hệ thống ngoài đổi, chỉ adapter đổi — đó là phép thử loose coupling.

### 6. Resilience tối thiểu cho mọi lời gọi ra ngoài
1. **Timeout** có ngân sách tổng (deadline propagation): service nhận deadline từ caller và trừ dần; không đặt timeout lớn hơn caller.
2. **Retry** chỉ khi idempotent và lỗi tạm thời (5xx/timeout/429); exponential backoff + full jitter; tối đa 2–3 lần; tôn trọng `Retry-After`.
3. **Circuit breaker** theo upstream; khi mở → trả fallback hợp lệ (cache cũ, giá trị mặc định đã đánh dấu `stale`) thay vì lỗi.
4. **Bulkhead**: pool/semaphore riêng cho từng upstream để một upstream chậm không nuốt hết thread/connection.
5. **Load shedding**: quá tải thì từ chối sớm (`503` + `Retry-After`) thay vì xếp hàng vô hạn.
6. **Health**: tách `liveness` (process sống) và `readiness` (phụ thuộc cốt lõi sẵn sàng); không để readiness phụ thuộc upstream không thiết yếu.

### 7. Bảo mật service-to-service
mTLS hoặc workload identity (SPIFFE/service mesh) + token có `aud` đúng service; scope tối thiểu; kiểm quyền ở service sở hữu tài nguyên, không tin header "user-id" thô từ gateway nếu không ký.

### 8. Dấu hiệu coupling cần sửa ngay
- Hai service phải deploy cùng lúc; shared library chứa entity/DTO nghiệp vụ; một service import repository của service khác; bảng dùng chung; chuỗi gọi đồng bộ ≥ 3 hop; event mang "lệnh" (`DoX`) thay vì "sự kiện" (`XDone`); consumer cần biết nội bộ producer để hiểu payload.
Khi phát hiện, nêu rõ dấu hiệu, tác động, và phương án sửa nhỏ nhất.

### 9. Mẫu đầu ra khi thiết kế một service mới
Trả về theo thứ tự: (1) trách nhiệm + dữ liệu sở hữu, (2) contract (API + event), (3) tương tác đồng bộ/bất đồng bộ kèm lý do, (4) lược đồ DB + migration, (5) xử lý lỗi & resilience, (6) cấu trúc thư mục (theo `bpmp-mfe-blueprint/references/repo-structure.md`), (7) kế hoạch test.


### Messaging & Resilience — chi tiết cài đặt

#### Mục lục
1. Schema outbox/inbox (PostgreSQL)
2. Relay outbox
3. Consumer idempotent
4. Saga orchestration tối giản
5. Retry/backoff/jitter
6. Versioning event
7. Kiểm thử

#### 1. Schema (PostgreSQL)
```sql
CREATE TABLE outbox (
  id           uuid PRIMARY KEY DEFAULT uuidv7(),      -- PG18+; cũ hơn: sinh ở app
  aggregate_id text        NOT NULL,
  type         text        NOT NULL,                    -- cases.case.opened.v1
  payload      jsonb       NOT NULL,
  headers      jsonb       NOT NULL DEFAULT '{}',
  created_at   timestamptz NOT NULL DEFAULT now(),
  published_at timestamptz
);
CREATE INDEX outbox_unpublished ON outbox (created_at) WHERE published_at IS NULL;

CREATE TABLE inbox (
  consumer   text        NOT NULL,
  event_id   uuid        NOT NULL,
  handled_at timestamptz NOT NULL DEFAULT now(),
  PRIMARY KEY (consumer, event_id)
);
```
Partial index `WHERE published_at IS NULL` giữ index nhỏ dù bảng lớn. Dọn bản ghi đã publish theo lịch (partition theo ngày, drop partition cũ).

#### 2. Relay outbox
- Poller: `SELECT ... WHERE published_at IS NULL ORDER BY created_at LIMIT :n FOR UPDATE SKIP LOCKED` → publish batch → `UPDATE ... SET published_at = now()` cùng transaction. `SKIP LOCKED` cho phép nhiều relay chạy song song không giẫm nhau.
- Thứ tự theo aggregate: gửi cùng `key = aggregate_id`; producer bật idempotence (`enable.idempotence=true`, `acks=all`).
- CDC (Debezium outbox event router) là lựa chọn khi độ trễ thấp/lượng lớn; vẫn giữ nguyên bảng outbox.

#### 3. Consumer idempotent (khung chung)
```
handle(event):
  begin tx
    inserted = INSERT INTO inbox(consumer,event_id) ON CONFLICT DO NOTHING
    if not inserted: commit; ack; return          # đã xử lý
    apply(event)                                   # chỉ side-effect trong cùng DB
    (tuỳ chọn) INSERT outbox(...)                  # phát event tiếp theo
  commit
  ack offset                                       # sau commit
```
Side-effect ra ngoài DB (gọi HTTP, gửi mail) → đẩy thành command vào outbox/queue riêng, không làm trong transaction.
Lỗi không thể xử lý (dữ liệu hỏng) → DLQ ngay, không retry vô ích; lỗi tạm thời → retry backoff.

#### 4. Saga orchestration tối giản
Trạng thái saga lưu bảng `saga_instance(id, type, state, step, data jsonb, version)`; mỗi bước là command + chờ event trả lời; mỗi bước có **hành động bù** (compensation) idempotent. Quy tắc: bước có thể thất bại nằm *trước* bước không thể hoàn tác; có timeout cho từng bước; trạng thái cuối luôn là `COMPLETED` hoặc `COMPENSATED` (hoặc `NEEDS_MANUAL` kèm hàng đợi cho con người). Với BPMP, quy trình dài hạn nên là workflow trong engine, không tự viết saga lặp lại engine.

#### 5. Retry/backoff/jitter
`sleep = random(0, min(cap, base * 2^attempt))` (full jitter), `base=100ms`, `cap=5s`, tối đa 3 lần, dừng khi hết deadline của caller. Chỉ retry khi: mạng/timeout, `429`, `502/503/504`. Không retry `4xx` khác. Lời gọi không idempotent chỉ retry nếu có Idempotency-Key.

#### 6. Versioning event
- Thêm field tuỳ chọn: giữ nguyên `v1`.
- Đổi nghĩa/xoá: `type` mới `...v2`; producer phát **cả hai** trong giai đoạn chuyển đổi, đo lag consumer `v1` về 0 rồi tắt.
- Schema registry (Avro/Protobuf/JSON Schema) với chế độ tương thích `BACKWARD_TRANSITIVE` cho consumer-first rollout.

#### 7. Kiểm thử
- Unit: domain thuần.
- Integration: Testcontainers (PostgreSQL + Kafka/Redpanda); kiểm tra gửi trùng event 2 lần → trạng thái không đổi.
- Chaos nhẹ: ngắt upstream, tăng độ trễ (Toxiproxy) → xác nhận timeout/breaker/fallback hoạt động và UI nhận lỗi có cấu trúc.
- Contract: Pact/schema-diff chạy trong CI cả hai phía.


### Gợi ý thư viện theo ngôn ngữ cho loose coupling

#### Java 21+/Spring Boot
- HTTP client: `RestClient` (đồng bộ, hợp virtual threads) hoặc `WebClient` nếu đã reactive; timeout cấu hình rõ connect/read.
- Resilience4j: `TimeLimiter`, `Retry` (với `IntervalFunction.ofExponentialRandomBackoff`), `CircuitBreaker`, `Bulkhead` (semaphore).
- Outbox: Spring Modulith Events (externalization + event publication registry) hoặc bảng outbox tự quản + `@Scheduled`/Debezium.
- Kafka: `spring-kafka` với `DefaultErrorHandler` + `DeadLetterPublishingRecoverer`; `ErrorHandlingDeserializer` để poison message không giết consumer.
- Kiểm ranh giới: Spring Modulith `ApplicationModules.verify()` hoặc ArchUnit.

#### Go
- HTTP: `net/http` + `http.Server` có `ReadHeaderTimeout/IdleTimeout`; client dùng chung `http.Client{Timeout}` với `Transport` tinh chỉnh (MaxIdleConnsPerHost).
- Resilience: `sony/gobreaker`, `cenkalti/backoff/v4` (hoặc tự viết 20 dòng), `golang.org/x/sync/errgroup`, `semaphore` cho bulkhead.
- Kafka: `franz-go` hoặc `segmentio/kafka-go`; commit offset thủ công sau commit DB.
- gRPC: deadline qua `context`, interceptor cho metadata/trace/lỗi; `buf` cho lint + breaking.
- DB: `pgx` pool + `sqlc`; outbox relay dùng `FOR UPDATE SKIP LOCKED`.

#### Rust
- HTTP/gRPC: `axum` + `tower` (layer `TimeoutLayer`, `ConcurrencyLimitLayer`, `LoadShedLayer`, `RetryLayer`), `tonic`.
- Client: `reqwest` với timeout; `tower` retry policy chỉ cho idempotent.
- Kafka: `rdkafka` hoặc `rskafka`; `sqlx` (kiểm tra truy vấn lúc biên dịch) cho outbox.
- Backpressure tự nhiên bằng `tokio::sync::mpsc` bounded + `Semaphore`.

#### Frontend (cho phía BFF/Node nếu có)
- Kiểu dữ liệu sinh từ contract (`openapi-typescript`, `@bufbuild/protobuf`); không khai báo lại tay.
- Mọi lời gọi qua `packages/api-client` trả `Result<T, ApiError>` (xem `error-handling-no-exception`).


---


## Microfrontend React Platform

> **Phạm vi áp dụng:** Xây dựng microfrontend React 19 trên nền Module Federation 2.0 (shell + remote) cho cockpit/UI của BPMP Platform — chia remote theo domain, share dependency singleton, manifest discovery, error boundary cách ly từng remote, giao tiếp liên remote qua contract, auth/i18n/telemetry dùng chung, tái sử dụng component tối đa (design system, headless, compound), lazy loading và ngân sách bundle. Áp dụng khi người dùng nhắc microfrontend, MFE, module federation, shell, remote, host, single-spa, design system, thư viện component dùng chung, tách frontend thành nhiều app, hoặc muốn tái sử dụng component giữa nhiều ứng dụng — kể cả khi họ chỉ nói "tách UI ra nhiều team".

Nguyên tắc cốt lõi: **remote triển khai độc lập, nhưng người dùng chỉ thấy một ứng dụng liền mạch**. Mọi quyết định dưới đây phục vụ ba điều đó: độc lập deploy, trải nghiệm liền mạch, và lỗi một remote không kéo sập cả trang.

### 1. Khi nào nên (và không nên) tách MFE
Tách khi có ≥ 2 team triển khai độc lập, hoặc domain có vòng đời release khác nhau, hoặc nhiều ứng dụng (nội bộ / toàn hàng / khách hàng) cần dùng lại tính năng. **Không tách** chỉ vì "thời thượng": một team + một domain → monolith frontend theo feature slice là đủ và nhanh hơn. Ranh giới remote = ranh giới domain/bounded context (khớp với service backend), không phải ranh giới kỹ thuật (header, footer).

### 2. Kiến trúc chuẩn
- **Shell (host)**: routing cấp cao, layout, auth session, i18n, theme, telemetry, error boundary, nạp remote. *Không chứa nghiệp vụ.*
- **Remote `mfe-<domain>`**: expose một **route module** (cả trang/feature) và tuỳ chọn vài **widget** có contract rõ. Mỗi remote có API/BFF và bounded context riêng.
- **Packages dùng chung** (xem `bpmp-mfe-blueprint/references/repo-structure.md`): `ui`, `tokens`, `api-client`, `app-kit`.
- Công nghệ nền (kiểm tra phiên bản hiện hành trước khi chốt): Module Federation 2.0 ổn định, chạy trên Rspack/webpack/Vite (`@module-federation/enhanced`, `@module-federation/vite`); React 19; React Compiler 1.0 (bật ở build, kèm `eslint-plugin-react-hooks`); TanStack Query/Router; TypeScript strict. Vite cần Node ^20.19 hoặc ≥ 22.12.

### 3. Module Federation 2.0 — cấu hình và quy tắc
Chi tiết + mẫu config: `references/module-federation.md`. Tóm lược:
1. **Manifest discovery**: host nạp `mf-manifest.json` của remote lúc runtime (URL lấy từ config/registry, không hard-code vào bundle) → đổi phiên bản remote không cần build lại host.
2. **Share singleton** cho thư viện có trạng thái: `react`, `react-dom`, router, `@tanstack/react-query`, `@bpmp/app-kit`; đặt `requiredVersion` theo semver range; remote không tự bundle bản React riêng.
3. **Type hints động**: bật sinh type của remote để host có autocomplete và build fail khi contract expose đổi.
4. **Cách ly lỗi**: mỗi remote bọc trong `ErrorBoundary` + `Suspense`; nạp remote thất bại (mạng/404/phiên bản lệch) → hiển thị UI thay thế có nút "Thử lại" và vẫn giữ điều hướng của shell.
5. **Preload thông minh**: preload remote theo ý định (hover menu, route kế tiếp) bằng API preload của runtime; không nạp tất cả lúc khởi động.
6. **CSS cô lập**: design token qua CSS variables ở shell; style remote dùng CSS Modules/`@layer` hoặc Tailwind với prefix; không selector toàn cục.

### 4. Giao tiếp giữa các remote (giữ loose coupling)
Thứ tự ưu tiên: (1) **URL** (route + query/hash — chia sẻ được, back/forward đúng), (2) **contract nhỏ qua `app-kit`** (session, locale, theme, feature flags – chỉ đọc), (3) **event bus typed** (`CustomEvent` hoặc emitter có schema; tên `domain.noun.verb`), (4) shared store — *tránh*, vì nó là coupling dữ liệu trá hình. Remote A không import code của remote B; cần dùng lại → đưa phần chung lên `packages/`.

### 5. Tái sử dụng component tối đa
Tháp tái sử dụng (từ ổn định nhất đến thay đổi nhiều nhất):
1. **tokens** (màu, spacing, typography, radius, motion) — dùng chung cho mọi app, kể cả app không phải React.
2. **headless primitives** (Radix/React Aria/Ark: Dialog, Combobox, Tabs…) — hành vi + a11y, không gắn style.
3. **ui components** (Button, DataTable, Form fields, Toast) — styled theo tokens, API nhỏ, hỗ trợ composition (compound components + slots) thay vì thêm prop cờ.
4. **feature widgets** (CaseTimeline, TaskList) — chỉ chia sẻ khi ≥ 2 remote thực sự dùng, expose qua MF kèm contract props + schema.
Quy tắc: component trong `ui` không gọi API, không biết nghiệp vụ; dữ liệu vào bằng props; hành vi mở rộng bằng `render props/slots`. Mỗi component có Storybook story + test a11y + visual regression. Chi tiết: `references/component-reuse.md`.

### 6. Dữ liệu & mạng ở frontend
- Server state = TanStack Query: cache key theo contract, `staleTime` có chủ đích, dedupe tự động, `prefetch` ở route loader/hover.
- Gom round-trip: mỗi màn hình dựa vào **một** endpoint tổng hợp (BFF/projection) thay vì 5 lời gọi tuần tự; song song hoá các lời gọi độc lập; tránh waterfall (loader cấp route nạp dữ liệu *cùng lúc* với nạp code remote).
- Mutation dùng optimistic update có rollback; danh sách dài dùng virtualization + keyset pagination (xem `perf-db-network`, `clean-responsive-ui`).

### 7. Auth, i18n, telemetry dùng chung
- Auth ở shell (OIDC; token trong bộ nhớ hoặc cookie `HttpOnly` qua BFF, không để refresh token trong `localStorage`); remote lấy `session` qua `app-kit`, không tự đăng nhập.
- Quyền hiển thị UI = *gợi ý UX* dựa trên claims/permission do server trả; quyền thật luôn được server kiểm tra.
- i18n: namespace theo remote, nạp lazy; ICU message format.
- Telemetry: OpenTelemetry web, `traceparent` đi theo mọi request, tag `remote.name` + `remote.version`; báo lỗi runtime kèm phiên bản remote.

### 8. Ngân sách hiệu năng (đặt làm cổng CI)
Shell JS ban đầu ≤ ~150 KB gzip; mỗi remote route ≤ ~100–150 KB gzip (không tính shared); LCP ≤ 2.5 s, INP ≤ 200 ms, CLS ≤ 0.1 trên thiết bị tầm trung. Dùng `size-limit`/Rsdoctor/`source-map-explorer`; chặn import cả thư viện (`lodash` → `lodash-es` từng hàm, icon theo tên).

### 9. Chống lỗi thường gặp
Hai bản React (kiểm `singleton`/`strictVersion`); remote đổi tên export làm host vỡ (dùng type hints + contract test); CSS rò rỉ giữa remote; remote tự giữ global state; host phụ thuộc thứ tự nạp remote; không có phương án khi remote không tải được. Mỗi mục có chỗ xử lý ở các phần trên — khi review, kiểm từng mục.


### Chiến lược tái sử dụng component

#### Mục lục
1. Phân tầng & quy tắc sở hữu
2. Thiết kế API component bền vững
3. Mẫu code: compound + slots
4. Dữ liệu vào component
5. Phiên bản & phát hành
6. Kiểm chứng

#### 1. Phân tầng & sở hữu
| Tầng | Chứa | Được biết | Không được biết |
|---|---|---|---|
| tokens | biến thiết kế | — | React, nghiệp vụ |
| headless | hành vi, a11y | tokens (tuỳ chọn) | style cứng, nghiệp vụ |
| ui | component có style | tokens, headless | API, domain |
| widgets | UI + dữ liệu nhỏ | ui, api-client | remote khác |
| features | trang nghiệp vụ | tất cả ở trên | feature khác (qua contract) |
Chỉ chuyển một thứ lên tầng trên khi đã có ≥ 2 nơi dùng và hình dạng ổn định ("rule of three" nhẹ).

#### 2. API component bền vững
- Props ít, có ý nghĩa; thay `isPrimary/isLarge/isGhost` bằng `variant`, `size` (union literal).
- Mở rộng bằng **slots** (`leading`, `trailing`, `renderRow`) và **compound components** thay vì thêm cờ.
- Kiểm soát/không kiểm soát (controlled/uncontrolled) hỗ trợ cả hai cho input phức tạp.
- Forward `ref`, `className` (hợp nhất bằng `cn`), và thuộc tính DOM còn lại; mặc định a11y đúng (role, aria, focus ring, thao tác bàn phím).
- Không tự gọi `fetch`; không đọc global; không phụ thuộc router cụ thể (nhận `href` + `onNavigate` hoặc dùng adapter `LinkComponent`).

#### 3. Mẫu code
```tsx
// packages/ui/src/data-table/index.tsx
export function DataTable<T>({ rows, getRowId, children }: DataTableProps<T>) { /* ... */ }
DataTable.Column = Column;       // <DataTable.Column id="status" header="Trạng thái" cell={(r)=>...} />
DataTable.Toolbar = Toolbar;     // slot cho bulk actions
DataTable.Empty = Empty;         // slot cho trạng thái rỗng
DataTable.Error = ErrorState;    // slot cho trạng thái lỗi

// dùng trong remote
<DataTable rows={rows} getRowId={(r)=>r.id}>
  <DataTable.Toolbar><BulkActions .../></DataTable.Toolbar>
  <DataTable.Column id="title" header="Tiêu đề" cell={(r)=>r.title} sortable />
  <DataTable.Empty>Chưa có hồ sơ nào</DataTable.Empty>
</DataTable>
```
Bảng/form/dialog/toast là bốn thành phần được tái sử dụng nhiều nhất trong cockpit nghiệp vụ → đầu tư vào chúng trước (virtualization, chọn nhiều dòng, bulk action, trạng thái lỗi từng dòng).

#### 4. Dữ liệu vào component
Component nhận **dữ liệu đã chuẩn hoá** và callback; adapter ở feature chuyển từ DTO sang view model. Nhờ vậy cùng một `DataTable` phục vụ hồ sơ, tác vụ, audit log mà không đổi mã.
Form: schema (zod/valibot) là nguồn sự thật cho validate + kiểu + thông báo lỗi; field component chỉ hiển thị.

#### 5. Phiên bản & phát hành
- `packages/ui` dùng semver + changeset; thay đổi breaking cần codemod nếu có thể.
- Chia sẻ qua MF `shared` (singleton) khi cần cập nhật đồng loạt, hoặc qua npm khi muốn cố định theo từng remote — chọn một chiến lược cho mỗi package và ghi vào ADR.
- Tree-shaking: export có tên, `sideEffects: false`, build ESM.

#### 6. Kiểm chứng
Storybook (mọi trạng thái: default/loading/empty/error/disabled/long-text/RTL) + `@storybook/addon-a11y` + Playwright component test + visual regression (Chromatic/Loki). Component không có story = chưa hoàn thành.


### Module Federation 2.0 — mẫu cấu hình & vận hành

#### Mục lục
1. Host (shell) với Vite
2. Remote với Vite
3. Nạp remote có cách ly lỗi
4. Registry/manifest & rollout
5. Rspack/webpack
6. Kiểm thử & kiểm tra

> Các tên option có thể thay đổi giữa phiên bản — đối chiếu tài liệu của `@module-federation/vite` / `@module-federation/enhanced` đang dùng trước khi sao chép.

#### 1. Host (shell) — Vite
```ts
// apps/shell/vite.config.ts
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import { federation } from '@module-federation/vite';

export default defineConfig({
  plugins: [
    react({ babel: { plugins: [['babel-plugin-react-compiler', {}]] } }),
    federation({
      name: 'shell',
      // remote khai báo động lúc runtime (xem mục 3/4), không cố định URL ở đây
      remotes: {},
      shared: {
        react:               { singleton: true, requiredVersion: '^19.0.0' },
        'react-dom':         { singleton: true, requiredVersion: '^19.0.0' },
        '@tanstack/react-query': { singleton: true },
        '@bpmp/app-kit':     { singleton: true },
      },
    }),
  ],
  build: { target: 'es2022' },
});
```

#### 2. Remote — Vite
```ts
// apps/mfe-cases/vite.config.ts
federation({
  name: 'mfeCases',
  filename: 'remoteEntry.js',
  manifest: true,                         // sinh mf-manifest.json
  exposes: {
    './routes': './src/app/routes.tsx',   // route module (trang đầy đủ)
    './CaseSummary': './src/features/case-summary/index.ts', // widget có contract
  },
  shared: { /* giống host, singleton cho react/react-dom/query/app-kit */ },
  dts: true,                              // type hints cho host
});
```
- `server.origin` + CORS đúng khi dev; production phục vụ qua CDN với `Cache-Control: immutable` cho file băm, và **no-cache cho `mf-manifest.json`**.

#### 3. Nạp remote có cách ly lỗi
```tsx
// packages/app-kit/src/remote.tsx
import { loadRemote } from '@module-federation/runtime';
import { lazy, Suspense } from 'react';

export function remoteComponent<P>(id: string, fallback: React.ReactNode) {
  const Lazy = lazy(async () => {
    const mod = await loadRemote<{ default: React.ComponentType<P> }>(id);
    if (!mod) throw new RemoteLoadError(id);       // loadRemote có thể trả null
    return mod;
  });
  return function Remote(props: P) {
    return (
      <RemoteErrorBoundary id={id} onRetry={() => location.reload()}>
        <Suspense fallback={fallback}><Lazy {...(props as any)} /></Suspense>
      </RemoteErrorBoundary>
    );
  };
}
```
`RemoteErrorBoundary` hiển thị thông điệp thân thiện + nút "Thử lại" + gửi telemetry (`remote.name`, `error.type`). Không để lỗi nuốt im lặng (xem `error-handling-no-exception`).

#### 4. Registry/manifest & rollout
- Host đọc danh sách remote từ một endpoint cấu hình (`/api/mfe-registry` → `{ name, manifestUrl, version, channel }`), gọi `registerRemotes` lúc khởi động. Đổi version = đổi registry, không build lại host.
- Rollout an toàn: canary theo cohort/feature flag; giữ N-1 phiên bản; rollback = trỏ registry về version cũ.
- Tương thích: remote công bố `contractVersion` (props/event); host từ chối nạp nếu lệch major và hiện fallback.

#### 5. Rspack/webpack
Dùng `@module-federation/enhanced/rspack` (hoặc `/webpack`): cấu hình `ModuleFederationPlugin` tương tự; chuyển từ webpack sang Rspack thường chỉ đổi import plugin. Rspack cho build nhanh hơn đáng kể ở monorepo lớn.

#### 6. Kiểm thử & kiểm tra
- Contract test: host render remote bằng mock manifest; kiểm props/event schema.
- E2E (Playwright): kịch bản "remote down" → shell vẫn điều hướng, hiện fallback.
- Kiểm bundle: không thấy `react` xuất hiện trong chunk remote (chứng tỏ share hoạt động); CI chặn khi vượt ngân sách.


---


## Clean & Responsive UI

> **Phạm vi áp dụng:** Xây dựng giao diện clean, responsive, dễ dùng cho cockpit nghiệp vụ BPMP — layout mobile-first (container query, grid, fluid type), design token, đủ bốn trạng thái loading/empty/error/success, bảng dữ liệu lớn (virtualization, sticky, bulk select), form chống lỗi, tối ưu cảm nhận tốc độ (skeleton, optimistic UI), accessibility cơ bản. Áp dụng khi người dùng nhờ làm/sửa/review UI, màn hình danh sách, form, dashboard, bảng, responsive, mobile, "giao diện đẹp", "UI sạch", "UX", hoặc hiển thị lỗi/tiến trình cho người dùng — kể cả khi họ chỉ mô tả chức năng mà chưa nói gì về giao diện.

UI "clean" ở đây = **ít thứ trên màn hình, nhưng đúng thứ, ở đúng trạng thái**. Với ứng dụng nghiệp vụ, sạch nghĩa là người dùng luôn biết: mình đang ở đâu, hệ thống đang làm gì, việc gì đã xong, lỗi là gì và làm gì tiếp.

### 1. Quy trình thiết kế một màn hình
1. Nêu **một tác vụ chính** của màn hình (ví dụ "duyệt hàng loạt hồ sơ"). Mọi thứ không phục vụ nó thì hạ cấp (menu phụ, drawer, tab).
2. Liệt kê **dữ liệu + trạng thái**: đang tải, rỗng, lỗi toàn trang, lỗi từng phần, đang lưu, đã lưu, không có quyền, offline.
3. Chọn mẫu layout (mục 2), dùng component từ `packages/ui` (xem `microfrontend-react-platform`); chỉ viết component mới khi chưa có.
4. Viết UI **mobile-first**, mở rộng dần bằng breakpoint/container query.
5. Kiểm theo checklist cuối tài liệu.

### 2. Layout & responsive
- **Mobile-first**, breakpoint theo nội dung (không theo thiết bị): ~`40rem`, `64rem`, `80rem`.
- Dùng **CSS Grid/Flex + `gap`**, đơn vị `rem`/`ch`/`%`; `clamp()` cho cỡ chữ và khoảng cách (fluid); `min-height: 100dvh` thay `100vh`.
- **Container queries** (`@container`) cho component tái sử dụng — component thích ứng theo chỗ nó được đặt (trong remote hẹp hay shell rộng), không theo viewport.
- Bảng trên mobile: chuyển thành **danh sách thẻ** (mỗi dòng một card, field quan trọng nhất ở trên) hoặc cuộn ngang có cột ghim; không thu nhỏ chữ để nhét vừa.
- Điều hướng: sidebar thu gọn ≥ 64rem; bottom bar/drawer dưới ngưỡng. Vùng chạm ≥ 44×44 px; khoảng cách giữa target ≥ 8 px.
- Không khoá hướng, không `overflow-x` ở body; hỗ trợ zoom 200% và chữ lớn.

### 3. Design token (một nguồn sự thật)
Màu ngữ nghĩa (`--color-bg`, `--color-surface`, `--color-text`, `--color-danger`…), thang spacing (4/8 px), radius, bóng, typography, motion — định nghĩa trong `packages/tokens` dạng CSS variables, có chế độ sáng/tối (`prefers-color-scheme` + `data-theme`). Không dùng mã màu thô trong component. Tương phản chữ ≥ 4.5:1 (3:1 cho chữ lớn/biểu tượng). Trạng thái không chỉ dựa vào màu (kèm icon/nhãn).

### 4. Bốn trạng thái bắt buộc (và trạng thái lỗi phải *có ích*)
| Trạng thái | Cách làm |
|---|---|
| Loading | Skeleton đúng hình dạng nội dung (tránh nhảy layout); chỉ spinner cho hành động ngắn; giữ dữ liệu cũ khi refetch (`keepPreviousData`) |
| Empty | Giải thích vì sao rỗng + hành động tiếp theo (nút tạo mới / xoá bộ lọc) |
| Error | Thông điệp bằng ngôn ngữ người dùng + **nguyên nhân gần đúng** + **việc có thể làm** (Thử lại / Liên hệ / Sửa trường X) + mã tham chiếu (`traceId`) để hỗ trợ tra cứu; lỗi cục bộ không che cả trang |
| Success | Xác nhận ngắn (toast/inline), không chặn thao tác; có "Hoàn tác" cho hành động đảo ngược được |
Ánh xạ lỗi kỹ thuật → thông điệp UX: `error-handling-no-exception/references/error-to-ux.md`. **Không bao giờ** để màn hình trắng, spinner vô hạn, hay lỗi chỉ ở console.

### 5. Bảng dữ liệu lớn & thao tác hàng loạt
- Virtualization (TanStack Virtual) khi > ~100 dòng; phân trang keyset hoặc infinite scroll có giữ vị trí; header sticky; cột ghim; độ rộng cột lưu theo người dùng.
- Chọn nhiều dòng: checkbox + "chọn tất cả trang này" / "chọn tất cả N kết quả" (tách bạch); thanh bulk action xuất hiện khi có chọn.
- Lọc/sắp xếp/phân trang **ở server** và phản ánh trong URL (chia sẻ, back/forward đúng).
- Thao tác hàng loạt: hiển thị tiến trình + kết quả từng dòng (xem `batch-bulk-operations`).
- Ô sửa nhanh tại chỗ: lưu optimistic + hiển thị lỗi ngay tại ô khi server từ chối.

### 6. Form chống lỗi
- Validate bằng schema dùng chung với kiểu; thông báo cạnh field, ngôn ngữ cụ thể ("Số điện thoại cần 10 chữ số"), không chỉ tô đỏ.
- Validate khi `blur` + khi submit; không báo lỗi trong lúc người dùng đang gõ lần đầu.
- Nút gửi: vô hiệu hoá khi đang gửi (chống double-submit) + gửi kèm `Idempotency-Key`; giữ nguyên dữ liệu đã nhập khi lỗi.
- Form dài → chia bước có lưu nháp tự động; cảnh báo khi rời trang có thay đổi chưa lưu.
- `autocomplete`, `inputmode`, `type` đúng cho bàn phím mobile.

### 7. Cảm nhận tốc độ
Skeleton thay vì spinner; optimistic update cho thao tác chắc chắn thành công; prefetch khi hover/focus; ảnh `loading="lazy"` + kích thước cố định; `content-visibility: auto` cho danh sách dài; tránh animation khiến layout shift; tôn trọng `prefers-reduced-motion`.

### 8. Accessibility cơ bản (không thương lượng)
HTML ngữ nghĩa (`button` ≠ `div`), nhãn cho mọi control, thứ tự focus hợp lý + focus ring nhìn thấy, đóng dialog bằng `Esc` và trả focus, thông báo thay đổi động bằng `aria-live`, bảng có `scope`/caption, ảnh có `alt`. Dùng headless primitive (Radix/React Aria) thay vì tự dựng widget phức tạp.

### 9. Checklist trước khi giao
- [ ] Dùng được ở 360 px, 768 px, 1280 px; không cuộn ngang ngoài ý muốn
- [ ] Đủ loading / empty / error / success / không quyền
- [ ] Bàn phím đi hết luồng chính; tương phản đạt; có nhãn cho control
- [ ] Không layout shift khi dữ liệu về; CLS ≈ 0
- [ ] Lỗi hiển thị cụ thể, có hành động tiếp theo và `traceId`
- [ ] Chỉ dùng token/component chung; không CSS toàn cục, không mã màu thô
- [ ] Danh sách dài có virtualization/phân trang; bulk action có tiến trình

Mẫu cụ thể (CSS, component trạng thái, bảng responsive): `references/ui-patterns.md`.


### Mẫu UI cụ thể

#### Mục lục
1. Token & CSS nền
2. Container query cho component
3. Trạng thái dữ liệu (`AsyncBoundary`)
4. Bảng responsive → thẻ
5. Thanh tiến trình thao tác hàng loạt
6. Form với Actions + schema

#### 1. Token & CSS nền
```css
/* packages/tokens/tokens.css */
:root {
  color-scheme: light dark;
  --space-1: .25rem; --space-2: .5rem; --space-3: .75rem; --space-4: 1rem; --space-6: 1.5rem;
  --radius: .5rem;
  --font-body: system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
  --text-sm: clamp(.875rem, .85rem + .1vw, .9375rem);
  --text-md: clamp(1rem, .95rem + .2vw, 1.125rem);
  --color-bg: #fff; --color-surface: #f6f7f9; --color-text: #111827;
  --color-muted: #4b5563; --color-border: #d9dde3;
  --color-primary: #0b5fff; --color-danger: #b42318; --color-success: #067647;
}
@media (prefers-color-scheme: dark) {
  :root:not([data-theme="light"]) {
    --color-bg: #0f1115; --color-surface: #171a21; --color-text: #e8eaee;
    --color-muted: #a3a9b5; --color-border: #2a2f3a; --color-primary: #6b9bff;
  }
}
:root[data-theme="dark"] { /* giống khối dark ở trên */ }
@media (prefers-reduced-motion: reduce) { * { animation: none !important; transition: none !important; } }
```
(Kiểm lại tỉ lệ tương phản thực tế bằng công cụ trước khi chốt bảng màu.)

#### 2. Container query
```css
.case-card-host { container-type: inline-size; }
.case-card { display: grid; gap: var(--space-3); }
@container (min-width: 36rem) { .case-card { grid-template-columns: 1fr auto; } }
```
Component co giãn theo vùng chứa, dùng được ở remote hẹp lẫn trang rộng.

#### 3. `AsyncBoundary` — một chỗ xử lý bốn trạng thái
```tsx
type Props<T> = { query: UseQueryResult<T, ApiError>; empty?: (d: T) => boolean;
  skeleton: ReactNode; emptyState: ReactNode; children: (d: T) => ReactNode };
export function AsyncBoundary<T>({ query, empty, skeleton, emptyState, children }: Props<T>) {
  if (query.isPending) return <>{skeleton}</>;
  if (query.isError)   return <ErrorState error={query.error} onRetry={() => query.refetch()} />;
  if (empty?.(query.data)) return <>{emptyState}</>;
  return <>{children(query.data)}{query.isFetching && <TopProgressBar />}</>;
}
```
`ErrorState` nhận `ApiError` có cấu trúc (`code`, `title`, `detail`, `traceId`, `retryable`) → chọn thông điệp + nút phù hợp. Một component, mọi màn hình nhất quán.

#### 4. Bảng responsive → thẻ
- ≥ 64rem: `<table>` ảo hoá, header sticky.
- < 64rem: render cùng dữ liệu bằng `renderCard(row)`; cột "chính" làm tiêu đề thẻ, tối đa 3–4 field phụ, phần còn lại trong "Xem thêm".
- Chọn component theo container width (`ResizeObserver`/container query), không theo `window.innerWidth`.

#### 5. Tiến trình thao tác hàng loạt
Hiển thị: `Đang xử lý 340/1.200 (28%)` + thanh tiến trình + nút Huỷ + khi xong: `1.150 thành công · 50 thất bại [Tải báo cáo lỗi] [Thử lại các dòng lỗi]`. Dữ liệu tiến trình lấy từ SSE/polling của job (xem `batch-bulk-operations`). Người dùng có thể rời trang; job tiếp tục và thông báo khi xong.

#### 6. Form với schema
```tsx
const Schema = z.object({ title: z.string().min(3, 'Tiêu đề cần ít nhất 3 ký tự'),
                          dueDate: z.coerce.date().min(new Date(), 'Hạn phải ở tương lai') });
// React Hook Form + zodResolver; submit gửi Idempotency-Key; lỗi server (errors[]) map ngược vào field theo `pointer`.
```
Lỗi server dạng `errors: [{ pointer: '/dueDate', detail: '...' }]` được map về đúng field — người dùng không bao giờ thấy "Có lỗi xảy ra" chung chung khi server biết rõ field nào sai.


---


## Error Handling: không exception lọt, không nuốt lỗi

> **Phạm vi áp dụng:** Thiết kế xử lý lỗi không để exception/panic lọt ra ngoài và không nuốt lỗi gây hỏng trải nghiệm người dùng, cho Java 21/Spring, Go, Rust và TypeScript/React trong hệ thống BPMP — Result/sealed type, phân loại lỗi (domain/validation/transient/bug), RFC 9457 problem+json, ánh xạ lỗi sang UX, error boundary, retry/idempotent, quan sát lỗi. Áp dụng khi người dùng nói về exception, try/catch, panic, unwrap, "nuốt lỗi", xử lý lỗi, validate input, null, lỗi hiển thị cho người dùng, "logic không được lỗi", độ tin cậy/robust, hoặc khi review code có khả năng ném lỗi — kể cả khi họ chỉ nhờ viết hàm/endpoint mới.

Hai mục tiêu thoạt nhìn mâu thuẫn nhưng cùng một nguyên tắc: **mọi lỗi dự đoán được là một giá trị trả về có kiểu, và mọi giá trị lỗi đều đến được đúng người cần biết**. Lỗi không dự đoán được (bug) thì thất bại *to và sớm* ở biên hệ thống, được ghi lại, và người dùng nhận thông báo an toàn kèm mã tham chiếu.

"Không xảy ra exception" không có nghĩa là giấu lỗi — nó nghĩa là **không dùng exception cho luồng điều khiển bình thường** và **chặn ở biên** những gì không lường trước.

### 1. Phân loại lỗi (quyết định cách xử lý)
| Loại | Ví dụ | Biểu diễn | Xử lý | Người dùng thấy |
|---|---|---|---|---|
| Validation | field sai định dạng | `Result` lỗi + danh sách field | trả ngay, không retry | lỗi cạnh field |
| Domain/Business | hồ sơ đã đóng, vượt hạn mức | `Result` lỗi domain (sealed/enum) | trả ngay | thông điệp nghiệp vụ + hành động |
| Not found / Conflict | không có tài nguyên, phiên bản lệch | lỗi domain | trả ngay | "Không tìm thấy"/"Đã bị người khác sửa — tải lại" |
| Transient | timeout, 503, deadlock, mất kết nối | lỗi có `retryable=true` | retry backoff (nếu idempotent) | "Thử lại" hoặc tự thử lại |
| Authz/Authn | hết phiên, thiếu quyền | lỗi riêng | không retry | đăng nhập lại / không có quyền |
| Bug / invariant bị phá | null bất ngờ, index ngoài mảng | panic/exception bắt ở **biên** | log đầy đủ + alert | "Lỗi hệ thống, mã `traceId`" |

### 2. Quy tắc vàng
1. **Biên rõ ràng**: parse & validate dữ liệu ở rìa (HTTP handler, consumer, form) thành kiểu domain hợp lệ ("parse, don't validate"); bên trong domain không cần kiểm lại và không thể nhận trạng thái bất hợp lệ.
2. **Lỗi dự đoán được = giá trị** (`Result<T,E>`, sealed interface, `(T, error)`); *không* ném exception cho "không tìm thấy"/"không hợp lệ".
3. **Không nuốt lỗi**: cấm `catch {}` rỗng, `_ = err`, `.ok()` bỏ lỗi, `catch(e){ console.log(e) }` rồi đi tiếp. Mỗi chỗ bắt lỗi phải làm **một** trong: xử lý thật sự (khôi phục/fallback có đánh dấu), chuyển đổi thành lỗi cấp cao hơn (giữ `cause`), hoặc trả lên. Ghi log **một lần** ở nơi cuối cùng xử lý (tránh log trùng ở mỗi tầng).
4. **Giữ ngữ cảnh**: wrap lỗi kèm `cause` + thông tin (id, thao tác); không làm mất stack/nguyên nhân gốc.
5. **Fallback phải trung thực**: khi dùng dữ liệu cache/giá trị mặc định, đánh dấu `stale`/`degraded` để UI hiển thị đúng ("Dữ liệu cập nhật lúc 10:02"), không giả vờ như bình thường.
6. **Thất bại một phần ≠ thất bại toàn bộ**: thao tác nhiều mục trả kết quả từng mục (xem `batch-bulk-operations`).
7. **Chặn ở biên cuối**: một handler/middleware toàn cục (HTTP, consumer, `ErrorBoundary`, `window.onunhandledrejection`) biến mọi thứ lọt qua thành phản hồi an toàn có `traceId` — người dùng không bao giờ thấy stack trace, màn hình trắng, hay spinner vô hạn.
8. **An toàn khi lặp lại**: lỗi retry-được chỉ khi thao tác idempotent (Idempotency-Key). Retry có giới hạn, jitter.
9. **Phòng bằng kiểu và lint**: bật lint cấm `unwrap`/`any`/catch rỗng; null-safety; kiểu `NonEmpty`, `Email`, `CaseId` thay chuỗi trần.

### 3. Hợp đồng lỗi trên dây (HTTP) — RFC 9457
```json
{
  "type": "https://errors.bpmp.example/case/already-closed",
  "title": "Hồ sơ đã đóng",
  "status": 409,
  "code": "CASE_ALREADY_CLOSED",
  "detail": "Hồ sơ 8F2A đã đóng lúc 10:02 nên không thể thêm tài liệu.",
  "traceId": "4bf92f3577b34da6a3ce929d0e0e4736",
  "retryable": false,
  "errors": [{ "pointer": "/documents/0", "detail": "..." }]
}
```
`code` ổn định (máy đọc), `title/detail` cho người đọc (i18n phía client dựa vào `code`), `traceId` để tra log, `retryable` cho phép client tự quyết. Không lộ SQL/stack/đường dẫn nội bộ. Event/consumer: lỗi xử lý → DLQ kèm `error.code`.

### 4. Cách làm theo ngôn ngữ
Mẫu code đầy đủ ở `references/per-language.md`. Tóm tắt:
- **Java 21**: `sealed interface Result<T,E>` + `record`; pattern-matching `switch` buộc xử lý đủ nhánh; `@RestControllerAdvice` là biên cuối; exception chỉ cho bug/infra, bắt ở advice.
- **Go**: `(T, error)` + `%w`, sentinel/typed error qua `errors.Is/As`; `recover` chỉ ở middleware biên; lint `errcheck`/`errorlint`.
- **Rust**: `Result<T, E>` + `thiserror`; cấm `unwrap/expect/panic/indexing` bằng clippy; `anyhow` chỉ ở `main`; panic hook + `catch_unwind` ở biên server nếu cần.
- **TypeScript/React**: `Result` dạng discriminated union ở `api-client`; `ErrorBoundary` theo vùng; TanStack Query `onError` toàn cục + cục bộ; không để Promise bị bỏ rơi.

### 5. Lỗi → trải nghiệm người dùng
Bảng ánh xạ `code`/loại → thông điệp, biểu tượng, hành động, vị trí hiển thị (inline/toast/trang): `references/error-to-ux.md`. Nguyên tắc: lỗi **gần nơi gây ra nó**, **nói được việc cần làm**, **không mất dữ liệu người dùng đã nhập**, **không đổ lỗi**.

### 6. Quan sát & cảnh báo
Mỗi lỗi có `traceId` xuyên suốt UI → gateway → service → consumer. Đếm theo `code` và loại (metric), chỉ alert trên *bug* và tỉ lệ transient bất thường, không alert trên lỗi nghiệp vụ bình thường. Log có cấu trúc, che dữ liệu nhạy cảm (PII, số tài khoản, token).

### 7. Checklist review
- [ ] Không còn catch rỗng / bỏ qua lỗi / `unwrap` ngoài test & khởi tạo
- [ ] Mọi đường lỗi có kiểu, được map sang HTTP/UX, có `traceId`
- [ ] Input ngoài biên đã parse thành kiểu hợp lệ
- [ ] Có biên cuối chặn lỗi không lường trước
- [ ] Fallback đánh dấu `stale/degraded`; retry chỉ cho idempotent
- [ ] Test cho nhánh lỗi (không chỉ happy path), kể cả timeout & dữ liệu xấu


### Ánh xạ lỗi → trải nghiệm người dùng

#### Mục lục
1. Bảng ánh xạ
2. Mẫu thông điệp
3. Vị trí hiển thị
4. Tự thử lại & khôi phục
5. Các lỗi UX hay gặp

#### 1. Bảng ánh xạ
| Nguồn | HTTP | Thông điệp gợi ý | Hành động | Vị trí |
|---|---|---|---|---|
| Validation field | 400/422 | Câu cụ thể theo field | Sửa field | Inline cạnh field + tóm tắt đầu form |
| Business rule | 409/422 | Giải thích quy tắc + hệ quả | Nút thay thế hợp lệ | Banner trong ngữ cảnh |
| Version conflict | 409/412 | "Hồ sơ vừa được người khác cập nhật" | Xem thay đổi / Tải lại / Ghi đè (nếu cho phép) | Dialog |
| Not found | 404 | "Không tìm thấy hoặc bạn không có quyền xem" | Về danh sách | Trang/vùng |
| Unauthenticated | 401 | "Phiên đã hết hạn" | Đăng nhập lại, giữ nguyên nội dung đang nhập | Dialog |
| Forbidden | 403 | "Bạn chưa có quyền thực hiện" | Yêu cầu quyền / Liên hệ | Inline/Banner |
| Rate limit | 429 | "Thao tác quá nhanh, thử lại sau N giây" | Tự đếm ngược rồi thử lại | Toast + nút tạm khoá |
| Transient | 502/503/504/timeout | "Hệ thống bận, chúng tôi sẽ thử lại" | Thử lại (tự động 1–2 lần) | Toast/vùng |
| Offline | — | "Mất kết nối" | Hàng đợi thao tác, đồng bộ khi có mạng | Banner toàn cục |
| Bug | 500 | "Có lỗi hệ thống. Mã hỗ trợ: `traceId`" | Thử lại / Sao chép mã | Vùng bị ảnh hưởng |
| Remote MFE tải lỗi | — | "Không tải được mô-đun X" | Thử lại; phần còn lại của app vẫn dùng được | Thay riêng vùng của remote |

i18n: client chọn thông điệp theo `code`; `detail` từ server chỉ làm dự phòng.

#### 2. Mẫu thông điệp (công thức: chuyện gì + vì sao + làm gì)
- Tệ: "Có lỗi xảy ra." / "Error 500" / "Invalid request".
- Tốt: "Không thể lưu hồ sơ vì hạn xử lý đã qua. Chọn ngày trong tương lai rồi lưu lại."
- Giọng văn: trung tính, không đổ lỗi người dùng, không thuật ngữ kỹ thuật; mã tham chiếu đặt phụ, có nút sao chép.

#### 3. Vị trí hiển thị
Lỗi xuất hiện **gần nơi gây ra** (field → inline; thao tác trên dòng → ngay dòng; tải trang → vùng nội dung). Toast chỉ cho thông tin tạm thời và không quan trọng; lỗi cần hành động thì không dùng toast tự biến mất. Không chặn cả màn hình nếu chỉ một phần hỏng.

#### 4. Tự thử lại & khôi phục
- Tự thử lại 1–2 lần (backoff) với lỗi transient của thao tác an toàn; sau đó mới hiện lỗi + nút thủ công.
- Giữ nguyên dữ liệu đã nhập; lưu nháp cục bộ (in-memory hoặc `sessionStorage` nếu được phép) trước khi gửi.
- Mutation lạc quan: rollback + giải thích khi server từ chối (đừng để dữ liệu "nhảy" im lặng).
- Dữ liệu cũ vẫn hiển thị khi refetch lỗi, kèm nhãn "Dữ liệu chưa được cập nhật" và nút làm mới.

#### 5. Lỗi UX hay gặp
Spinner vô hạn (thiếu timeout/biên lỗi); lỗi chỉ ở console; xoá form khi lỗi; một lỗi nhỏ làm trắng cả trang; toast lỗi biến mất trước khi đọc xong; cùng một lỗi hiện nhiều lần (log/toast trùng ở mỗi tầng); thông điệp khác nhau cho cùng `code` ở các màn hình (dùng một `ErrorState` chung).


### Mẫu xử lý lỗi theo ngôn ngữ

#### Mục lục
1. Java 21 + Spring
2. Go
3. Rust
4. TypeScript / React

#### 1. Java 21 + Spring
```java
public sealed interface Result<T, E> {
  record Ok<T, E>(T value) implements Result<T, E> {}
  record Err<T, E>(E error) implements Result<T, E> {}
  default <U> Result<U, E> map(java.util.function.Function<T, U> f) {
    return switch (this) { case Ok<T,E> ok -> new Ok<>(f.apply(ok.value())); case Err<T,E> e -> new Err<>(e.error()); };
  }
  default <U> Result<U, E> flatMap(java.util.function.Function<T, Result<U, E>> f) {
    return switch (this) { case Ok<T,E> ok -> f.apply(ok.value()); case Err<T,E> e -> new Err<>(e.error()); };
  }
}

public sealed interface CaseError {
  record NotFound(CaseId id) implements CaseError {}
  record AlreadyClosed(CaseId id, Instant closedAt) implements CaseError {}
  record Invalid(List<FieldError> fields) implements CaseError {}
  record Unavailable(String upstream) implements CaseError {}       // transient
}

// Use case: không ném exception cho lỗi dự đoán được
public Result<CaseView, CaseError> addDocument(AddDocument cmd) {
  return repo.find(cmd.caseId())
      .<Result<Case, CaseError>>map(Result.Ok::new)
      .orElseGet(() -> new Result.Err<>(new CaseError.NotFound(cmd.caseId())))
      .flatMap(c -> c.addDocument(cmd.doc()))        // domain trả Result
      .map(mapper::toView);
}

// Controller: switch đầy đủ nhánh (compiler ép), map sang ProblemDetail
return switch (service.addDocument(cmd)) {
  case Result.Ok<CaseView, CaseError>(var v) -> ResponseEntity.ok(v);
  case Result.Err<CaseView, CaseError>(var e) -> problems.toResponse(e);   // 404/409/422/503 + traceId
};
```
- Biên cuối: `@RestControllerAdvice` xử lý `Exception` còn sót → `ProblemDetail` 500 với `traceId`, log ERROR một lần; bật `spring.mvc.problemdetails.enabled=true`.
- Kafka consumer: `DefaultErrorHandler` + DLQ; `ErrorHandlingDeserializer`.
- Tránh `@Transactional` rollback ngầm do exception bị nuốt: kiểm cờ `rollbackFor`, không bắt exception rồi bỏ trong transaction.
- `Optional` chỉ cho "có thể vắng" ở giá trị trả về, không làm field/tham số.

#### 2. Go
```go
type Kind int
const ( KindInvalid Kind = iota+1; KindNotFound; KindConflict; KindTransient; KindInternal )

type Error struct { Kind Kind; Code string; Msg string; Fields []FieldError; Err error }
func (e *Error) Error() string { return e.Code + ": " + e.Msg }
func (e *Error) Unwrap() error { return e.Err }

func (s *Service) AddDocument(ctx context.Context, cmd AddDocument) (CaseView, error) {
  c, err := s.repo.Find(ctx, cmd.CaseID)
  if err != nil { return CaseView{}, fmt.Errorf("add document: find case %s: %w", cmd.CaseID, err) }
  if c.Closed() { return CaseView{}, &Error{Kind: KindConflict, Code: "CASE_ALREADY_CLOSED", Msg: "case closed"} }
  ...
}
// Biên HTTP: errors.As(err, &appErr) → map Kind→status; lỗi không phải *Error → 500 + traceId
```
- Middleware `recover()` ở biên: log stack, trả 500 problem+json; không dùng `panic` làm luồng thường.
- Không bỏ lỗi: `golangci-lint` bật `errcheck`, `errorlint`; kiểm `defer rows.Close()`/`resp.Body.Close()` (`bodyclose`).
- Goroutine: dùng `errgroup`, trả lỗi đầu tiên và huỷ context; không `go func(){...}()` mà bỏ lỗi.

#### 3. Rust
```rust
#[derive(Debug, thiserror::Error)]
pub enum CaseError {
    #[error("case {0} not found")] NotFound(CaseId),
    #[error("case {id} already closed")] AlreadyClosed { id: CaseId, closed_at: OffsetDateTime },
    #[error("invalid input")] Invalid(Vec<FieldError>),
    #[error("upstream unavailable: {0}")] Unavailable(&'static str),
    #[error(transparent)] Db(#[from] sqlx::Error),
}

pub async fn add_document(repo: &impl CaseRepo, cmd: AddDocument) -> Result<CaseView, CaseError> {
    let case = repo.find(cmd.case_id).await?.ok_or(CaseError::NotFound(cmd.case_id))?;
    let case = case.add_document(cmd.doc)?;               // domain trả Result
    Ok(case.into())
}
// Biên axum: impl IntoResponse for CaseError → problem+json (+traceId)
```
- `Cargo.toml`/`lib.rs`: `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]` (ngoại lệ trong `#[cfg(test)]`).
- Dùng `.get(i)`, `checked_add`, `try_from` thay vì index/ép kiểu có thể panic/tràn số.
- Biên server: `tower_http::catch_panic::CatchPanicLayer` để panic của handler thành 500 có kiểm soát; panic hook ghi log + metric.
- `anyhow::Context` chỉ ở `bin`; thư viện trả enum lỗi cụ thể để caller `match`.

#### 4. TypeScript / React
```ts
export type Result<T, E> = { ok: true; value: T } | { ok: false; error: E };
export type ApiError = { code: string; title: string; detail?: string; status: number;
  traceId?: string; retryable: boolean; fields?: { pointer: string; detail: string }[] };

export async function call<T>(req: () => Promise<Response>, parse: (u: unknown) => T): Promise<Result<T, ApiError>> {
  try {
    const res = await req();
    if (!res.ok) return { ok: false, error: await toApiError(res) };       // đọc problem+json, có fallback
    return { ok: true, value: parse(await res.json()) };                    // parse bằng schema
  } catch (e) {
    return { ok: false, error: networkError(e) };                           // offline/timeout → retryable
  }
}
```
- TanStack Query: `queryFn` ném/ trả `ApiError` đã chuẩn hoá; `QueryCache({ onError })` cho telemetry toàn cục + `ErrorState` cục bộ cho UX.
- `ErrorBoundary` bao từng vùng (route, widget, remote); `window.addEventListener('unhandledrejection', ...)` ghi telemetry. Mỗi `async` handler trong event có `try/catch` hoặc đi qua `call()`; không để Promise rơi.
- `catch (e: unknown)` → thu hẹp kiểu; không `catch (e: any)`.
- Dữ liệu ngoài biên (API, `localStorage`, `postMessage`, query string) luôn qua schema trước khi dùng.


---


## Performance: Database · Network · Memory

> **Phạm vi áp dụng:** Tối ưu hiệu năng toàn tuyến cho microfrontend/microservice BPMP — tối ưu PostgreSQL (index, EXPLAIN, keyset pagination, N+1, batch/COPY, partition, projection/read model), giảm round-trip mạng (BFF, endpoint tổng hợp, batch API, HTTP/2-3, gRPC, ETag/cache, DataLoader), cache nhiều tầng (Redis, HTTP, TanStack Query), tối ưu bộ nhớ và bundle. Áp dụng khi người dùng nói chậm, hiệu năng, latency, throughput, tối ưu SQL/query, index, N+1, cache, Redis, giảm số lần gọi API, bộ nhớ/memory leak, bundle size, Core Web Vitals, hoặc muốn thiết kế endpoint/màn hình "nhanh" — kể cả khi họ chưa đo được nút thắt.

Quy trình bất biến: **Đo → Tìm nút thắt → Sửa một thứ → Đo lại**. Nhưng thiết kế sẵn những mẫu rẻ (batch, keyset, projection, cache có hiệu lực) để khỏi phải vá muộn.

### 1. Ngân sách (đặt trước khi tối ưu)
| Lớp | Mục tiêu tham chiếu |
|---|---|
| API đọc (p95) | ≤ 200 ms; truy vấn đơn ≤ 20–50 ms |
| API ghi (p95) | ≤ 300–500 ms |
| Số request để dựng một màn hình | 1 (tối đa 2–3, song song) |
| LCP / INP / CLS | ≤ 2.5 s / ≤ 200 ms / ≤ 0.1 |
| JS ban đầu của shell | ≤ ~150 KB gzip |
Ngân sách là cổng CI/alert, không phải khẩu hiệu. Con số cụ thể điều chỉnh theo SLO thực của hệ thống.

### 2. Database (PostgreSQL) — thứ tự kiểm tra
1. **Đọc plan thật**: `EXPLAIN (ANALYZE, BUFFERS)`; nhìn Seq Scan trên bảng lớn, `rows` ước tính lệch xa thực tế (→ `ANALYZE`/statistics), Sort tràn đĩa, Nested Loop trên tập lớn. Bật `pg_stat_statements` + `auto_explain`, xếp truy vấn theo tổng thời gian.
2. **N+1**: phát hiện bằng đếm query mỗi request (test đếm query, log). Sửa bằng join/`IN (...)`/`= ANY($1)` một lần, `JOIN FETCH`/`@EntityGraph` (JPA), DataLoader (GraphQL), hoặc projection riêng.
3. **Index đúng**: khớp thứ tự cột với `WHERE` + `ORDER BY` (bằng trước, khoảng/sort sau); partial index cho tập con nóng (`WHERE status='OPEN'`); covering index (`INCLUDE`) để index-only scan; GIN cho `jsonb`/full-text; BRIN cho bảng append-only theo thời gian. Mỗi index làm chậm ghi — xoá index không dùng (`pg_stat_user_indexes`).
4. **Phân trang keyset** thay `OFFSET`: `WHERE (created_at, id) < ($1,$2) ORDER BY created_at DESC, id DESC LIMIT $3`; index khớp cặp cột.
5. **Chọn đúng cột**: không `SELECT *`; không kéo cột lớn (jsonb/bytea) khi không cần; DTO projection thay vì nạp entity đầy đủ.
6. **Ghi theo lô**: `INSERT ... VALUES (...),(...)` nhiều dòng hoặc `COPY` cho khối lớn; `UPDATE ... FROM (VALUES ...)`; JDBC `reWriteBatchedInserts=true` + `hibernate.jdbc.batch_size`; tránh round-trip theo dòng.
7. **Transaction ngắn**: không gọi mạng bên trong transaction; khoá đúng mức (`SELECT ... FOR UPDATE SKIP LOCKED` cho hàng đợi); thứ tự khoá nhất quán để tránh deadlock.
8. **Kết nối**: pool nhỏ vừa đủ (CPU×2 + disk là điểm khởi đầu), PgBouncer (transaction mode) khi nhiều instance; đặt `statement_timeout`, `idle_in_transaction_session_timeout`, `lock_timeout`.
9. **Quy mô lớn**: partition theo thời gian (drop partition thay DELETE), read replica cho báo cáo (chấp nhận trễ), vacuum/autovacuum theo bảng nóng.
10. **Read model**: màn hình tổng hợp nhiều nguồn → bảng/projection dựng sẵn bằng event (CQRS nhẹ) thay vì join xuyên service lúc request.
Mẫu SQL, bảng quyết định index, checklist JPA: `references/postgres-optimization.md`.

### 3. Giảm round-trip mạng
| Vấn đề | Giải pháp |
|---|---|
| UI gọi nhiều API tuần tự (waterfall) | BFF/endpoint tổng hợp theo màn hình; hoặc song song hoá + prefetch ở route loader |
| Nhiều thao tác nhỏ cùng loại | **Batch endpoint** (`POST /cases:batchGet`, `:batchUpdate`) với giới hạn kích thước & kết quả từng phần tử |
| Dữ liệu thừa | Field selection/sparse fieldset, nén `br/gzip`, phân trang |
| Tải lại dữ liệu không đổi | `ETag`/`If-None-Match` (304), `Cache-Control` + `stale-while-revalidate`, TanStack Query `staleTime` |
| Handshake mỗi lần | HTTP/2 hoặc HTTP/3 (multiplex), keep-alive, connection pool phía service-to-service |
| Gọi service-service chuỗi | Projection/replica cục bộ; gRPC streaming cho luồng; không quá 1 hop trên đường găng |
| Cập nhật thời gian thực | SSE/WebSocket thay polling dày; polling thì backoff + `ETag` |
Chi tiết kiểu endpoint và ví dụ BFF: `references/network-roundtrip.md`.

### 4. Cache nhiều tầng (và cách giữ đúng)
Trình duyệt (HTTP cache + TanStack Query) → CDN (asset băm, manifest no-cache) → BFF/service (Redis) → DB. Mỗi tầng cần: **khoá rõ ràng**, **TTL có lý do**, **chiến lược vô hiệu** (event-driven invalidation theo aggregate id hoặc version trong khoá), **chống cache stampede** (single-flight/lock, TTL jitter, stale-while-revalidate), **cache âm** có TTL ngắn. Không cache dữ liệu phụ thuộc quyền người dùng ở tầng chia sẻ nếu khoá không chứa chủ thể phân quyền. Khi cache lỗi → đọc nguồn, không làm hỏng request.

### 5. Bộ nhớ & CPU
- **Streaming** thay vì nạp cả tập: đọc/ghi file, export, truy vấn lớn qua cursor/`Flux`/iterator; kích thước chunk cố định, bộ đệm có giới hạn (backpressure).
- Tránh giữ tham chiếu thừa: cache có giới hạn (LRU/TTL), listener/timer được dọn, map/slice cấp phát trước (`with_capacity`/`make(..., n)`), tái dùng buffer (`sync.Pool`, object pool có chủ đích).
- Java: tránh boxing trong vòng nóng, `record`/giá trị nhỏ, chọn GC theo mục tiêu (ZGC/G1), virtual threads cho I/O; kiểm rò rỉ bằng heap dump/JFR.
- Go: pprof (CPU, heap, goroutine), tránh goroutine leak, giảm cấp phát ở đường nóng (kiểm bằng `-benchmem`).
- Rust: tránh `clone` thừa, dùng `Cow`/`Bytes`, `SmallVec` khi hợp lý; đo bằng `criterion` + `dhat`/`heaptrack`.
- Frontend: tách chunk theo route/remote, import theo tên, ảnh định dạng hiện đại + kích thước đúng, virtualization, React Compiler thay memo tay, dọn subscription/observer trong `useEffect` cleanup, Web Worker cho tính toán nặng.
- Thuật toán: đổi cấu trúc dữ liệu (map/set, heap, trie) trước khi vi tối ưu; xem `patterns-algorithms-selection`.

### 6. Quan sát hiệu năng
Metric RED (rate/errors/duration) mỗi endpoint; trace phân rã thời gian (DB, upstream, serialize); slow-query log; Web Vitals thực địa (RUM) gắn `remote.name`. Kiểm hồi quy bằng benchmark/load test (k6) trong CI cho đường găng.

### 7. Checklist
- [ ] Đã `EXPLAIN` truy vấn mới; không Seq Scan ngoài ý muốn; index khớp truy vấn
- [ ] Không N+1 (có test đếm query); không `SELECT *`; danh sách dùng keyset
- [ ] Ghi theo lô; transaction ngắn, không I/O mạng bên trong
- [ ] Màn hình dựng bằng ≤ 2–3 request song song; có batch endpoint cho thao tác lặp
- [ ] Có chiến lược cache + invalidation + chống stampede
- [ ] Không nạp cả tập lớn vào bộ nhớ; có backpressure
- [ ] Bundle/latency trong ngân sách; có đo trước/sau


### Giảm round-trip mạng — mẫu endpoint & BFF

#### Mục lục
1. Chẩn đoán waterfall
2. BFF / endpoint theo màn hình
3. Batch endpoint chuẩn
4. Cache HTTP (ETag, SWR)
5. Song song hoá & prefetch phía client
6. Giao thức & hạ tầng
7. Thời gian thực

#### 1. Chẩn đoán waterfall
Mở tab Network/Performance, tìm chuỗi request nối đuôi (B chỉ bắt đầu sau A) và số request/trang. Nguyên nhân thường gặp: component con tự fetch sau khi cha render, phụ thuộc dữ liệu giữa các call, nạp code remote rồi mới fetch dữ liệu. Giải pháp: nâng việc fetch lên route loader (chạy song song với nạp code), gộp bằng BFF, hoặc prefetch.

#### 2. BFF / endpoint theo màn hình
```
GET /ui/cases/{id}/overview
→ { case, assignee, openTasks[ ≤20 ], recentDocuments[ ≤10 ], permissions, updatedAt }
```
- BFF gọi nội bộ **song song** (deadline chung, mỗi upstream có timeout riêng), gộp kết quả, **trả phần thành công + đánh dấu phần thiếu** (`sections.documents = { status: "unavailable", retryable: true }`) thay vì lỗi toàn trang.
- BFF thuộc về team UI (một BFF/ứng dụng hoặc remote), chỉ chứa gộp/biến đổi, **không chứa nghiệp vụ**; nghiệp vụ ở service.
- Ưu tiên đọc từ projection thay vì fan-out nhiều service nếu màn hình nóng.

#### 3. Batch endpoint chuẩn
```
POST /v1/cases:batchGet        { "ids": ["...","..."] }            (≤ 200 ids)
→ 200 { "results": [ {"id":"..","status":"ok","data":{..}}, {"id":"..","status":"error","error":{"code":"NOT_FOUND"}} ] }
```
- Luôn trả kết quả **từng phần tử** (một phần tử lỗi không làm hỏng cả lô); giữ thứ tự hoặc kèm `id` tương quan.
- Giới hạn số phần tử + kích thước payload; vượt → `413/422` rõ ràng.
- Thao tác ghi hàng loạt dài → `202` + job (xem `batch-bulk-operations`).
- Phía client: gom yêu cầu trong cùng "tick" (DataLoader pattern) thành một batch.

#### 4. Cache HTTP
- Tài nguyên GET đọc nhiều: `ETag` (hash phiên bản/`updatedAt`) + `Cache-Control: private, max-age=0, must-revalidate` → 304 tiết kiệm payload; hoặc `max-age=N, stale-while-revalidate=M` cho dữ liệu chịu trễ.
- Asset băm tên: `public, max-age=31536000, immutable`. `mf-manifest.json`/`index.html`: `no-cache`.
- `Vary` đúng (`Accept-Encoding`, `Authorization` nếu cần); không để CDN cache phản hồi riêng tư.
- Ghi (PUT/PATCH) hỗ trợ `If-Match` để chống ghi đè (optimistic concurrency) + trả `ETag` mới.

#### 5. Song song hoá & prefetch (client)
```ts
// route loader: dữ liệu và code remote cùng lúc
export const loader = ({ params }) => Promise.all([
  queryClient.ensureQueryData(overviewQuery(params.id)),
  preloadRemote('mfeCases/routes'),
]);
```
Prefetch khi hover/focus liên kết; `staleTime` đủ dài để điều hướng quay lại không gọi lại; huỷ request khi rời màn hình (`AbortSignal`) để không lãng phí.

#### 6. Giao thức & hạ tầng
- HTTP/2 (multiplex) bật mặc định ở ingress; HTTP/3 nếu CDN/ingress hỗ trợ cho mạng di động.
- Nén `br` cho text tĩnh, `gzip/zstd` động; payload JSON gọn (tên field ngắn gọn hợp lý, bỏ field null thừa).
- Service-service nội bộ: gRPC (binary, streaming, deadline) hoặc HTTP/2 keep-alive pooling; đặt `MaxIdleConnsPerHost`/pool đủ lớn.
- Giảm hop: gateway không làm thêm vòng gọi; đặt service thường nói chuyện với nhau cùng AZ/node pool.

#### 7. Thời gian thực
SSE cho luồng một chiều (tiến trình job, thông báo) — đơn giản, qua HTTP/2, tự kết nối lại; WebSocket khi cần hai chiều. Tránh polling < 5 s; nếu buộc polling: backoff theo trạng thái + `ETag`/`If-None-Match`, dừng khi tab ẩn (`visibilitychange`).


### PostgreSQL — mẫu & bảng quyết định

#### Mục lục
1. Quy trình đọc EXPLAIN
2. Chọn loại index
3. Keyset pagination
4. Ghi theo lô
5. Hàng đợi bằng SKIP LOCKED
6. JPA/Hibernate checklist
7. Read model cho màn hình tổng hợp
8. Cấu hình an toàn

> Một số tính năng phụ thuộc phiên bản PostgreSQL (ví dụ `uuidv7()` từ 18); kiểm tra phiên bản đang chạy.

#### 1. Đọc EXPLAIN
```sql
EXPLAIN (ANALYZE, BUFFERS, VERBOSE) SELECT ...;
```
| Dấu hiệu | Nghĩa | Hướng xử lý |
|---|---|---|
| `Seq Scan` trên bảng lớn với filter chọn lọc | thiếu/không dùng được index | thêm index khớp điều kiện; kiểm kiểu dữ liệu/hàm bọc cột |
| `rows=10` ước tính vs `actual rows=500000` | thống kê lệch | `ANALYZE`, tăng `default_statistics_target`, extended statistics |
| `Sort Method: external merge` | sort tràn đĩa | index theo `ORDER BY`, tăng `work_mem` có kiểm soát |
| `Nested Loop` với outer lớn | join kém | index ở phía inner, đổi thứ tự, kiểm thống kê |
| `Buffers: read` cao | nhiều I/O đĩa | index/covering, giảm cột, cache |
| `Rows Removed by Filter` lớn | lọc muộn | partial index/composite index |

#### 2. Chọn index
| Truy vấn | Index |
|---|---|
| `WHERE a = ? AND b = ? ORDER BY c` | `(a, b, c)` |
| Tập con nóng `status='OPEN'` | partial `(...) WHERE status='OPEN'` |
| Chỉ cần vài cột | `INCLUDE (...)` → index-only scan |
| Tìm trong `jsonb` | GIN (`jsonb_path_ops` nếu chỉ `@>`) |
| Tìm văn bản | GIN `tsvector` / `pg_trgm` cho LIKE `%x%` |
| Bảng append theo thời gian rất lớn | BRIN trên cột thời gian |
| Tránh trùng | UNIQUE (partial nếu có điều kiện) |
Quy tắc: không bọc cột trong hàm ở `WHERE` (dùng expression index nếu bắt buộc); tạo index `CONCURRENTLY` trên bảng đang chạy; xoá index trùng/không dùng.

#### 3. Keyset pagination
```sql
-- trang đầu
SELECT id, title, created_at FROM cases
WHERE tenant_id = $1
ORDER BY created_at DESC, id DESC
LIMIT 50;
-- trang kế tiếp (cursor = (created_at, id) của dòng cuối)
SELECT id, title, created_at FROM cases
WHERE tenant_id = $1 AND (created_at, id) < ($2, $3)
ORDER BY created_at DESC, id DESC
LIMIT 50;
-- index: (tenant_id, created_at DESC, id DESC)
```
Cursor mã hoá (base64 JSON) và ký/kiểm hợp lệ; trả `nextCursor` hoặc `null`. Tổng số bản ghi chỉ trả khi thật sự cần (đếm chính xác tốn kém; dùng ước lượng hoặc đếm bất đồng bộ).

#### 4. Ghi theo lô
```sql
-- nhiều dòng một câu lệnh
INSERT INTO items (id, case_id, name) SELECT * FROM unnest($1::uuid[], $2::uuid[], $3::text[]);
-- upsert
INSERT INTO items (...) VALUES ... ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name;
-- khối lớn
COPY items (id, case_id, name) FROM STDIN (FORMAT binary);
```
Kích thước lô 500–5.000 dòng tuỳ độ rộng dòng; mỗi lô một transaction để lỗi không huỷ toàn bộ; ghi nhận lô thất bại để thử lại. Với dữ liệu nhập lớn từ file, validate trước ở bảng staging rồi merge.

#### 5. Hàng đợi bằng SKIP LOCKED
```sql
WITH picked AS (
  SELECT id FROM jobs WHERE state='QUEUED' ORDER BY priority DESC, created_at
  FOR UPDATE SKIP LOCKED LIMIT 20)
UPDATE jobs j SET state='RUNNING', locked_at=now(), worker=$1
FROM picked WHERE j.id = picked.id RETURNING j.*;
```
Thêm `lease`/`heartbeat` để thu hồi job của worker chết (`locked_at < now() - interval '5 min'`).

#### 6. JPA/Hibernate checklist
- `spring.jpa.open-in-view=false`; truy vấn đọc dùng DTO projection (interface/record) hoặc `@Query` constructor expression.
- N+1: `@EntityGraph`/`JOIN FETCH` có chọn lọc; **không** fetch nhiều collection cùng lúc (Cartesian) → tách truy vấn + `@BatchSize` hoặc `hibernate.default_batch_fetch_size`.
- Mọi association `@ManyToOne`/`@OneToOne` đặt `LAZY`.
- Batch: `hibernate.jdbc.batch_size=50`, `order_inserts/order_updates=true`; ID dùng sequence (IDENTITY làm tắt batch insert) hoặc UUID sinh ở app.
- Bulk update/delete bằng `@Modifying` JPQL/SQL; `StatelessSession`/JDBC cho lô lớn; `flush()/clear()` định kỳ để không phình persistence context.
- `@Transactional(readOnly = true)` cho truy vấn đọc.

#### 7. Read model cho màn hình tổng hợp
Màn hình "tổng quan hồ sơ" cần dữ liệu từ 4 service → service `projection` nghe event của 4 service, cập nhật bảng phẳng `case_overview` (denormalized, index theo truy vấn UI) → BFF đọc **một** truy vấn. Đánh đổi: nhất quán cuối cùng (độ trễ vài trăm ms–giây) — hiển thị `updatedAt` và cho phép làm mới.

#### 8. Cấu hình an toàn
```
statement_timeout = '5s'            -- OLTP; đặt riêng cho job/báo cáo
lock_timeout = '2s'
idle_in_transaction_session_timeout = '30s'
```
Đặt theo role/service; job dài dùng role riêng với timeout lớn hơn.


---


## Batch & Bulk Operations

> **Phạm vi áp dụng:** Thiết kế và triển khai xử lý batch/bulk end-to-end cho BPMP — API thao tác hàng loạt (batchGet, bulk update), job bất đồng bộ 202 Accepted với tiến trình SSE, partial success theo từng dòng, import/export file lớn (CSV/Excel) có staging + validate, idempotency, chunking, backpressure, retry dòng lỗi, huỷ job, và UI chọn nhiều/bulk action/báo cáo lỗi. Áp dụng khi người dùng nói batch, bulk, hàng loạt, import/export, upload Excel/CSV, xử lý file lớn, job nền, tiến trình, xử lý nhiều hồ sơ cùng lúc, "chạy lại các dòng lỗi" — kể cả khi họ chỉ nói "cho phép chọn nhiều và duyệt".

Batch tốt có ba tính chất: **nhanh** (xử lý theo lô, song song có kiểm soát), **bền** (chạy lại không hỏng, tiếp tục được sau sự cố), **minh bạch** (người dùng biết từng mục thành công/thất bại và vì sao).

### 1. Chọn mô hình theo kích thước
| Quy mô | Mô hình | Phản hồi |
|---|---|---|
| ≤ ~200 mục, xử lý < ~2 s | Bulk đồng bộ (`:batchUpdate`) | `200` + kết quả từng mục |
| 200 – vài chục nghìn mục, hoặc > 2 s | Job bất đồng bộ | `202 Accepted` + `Location: /jobs/{id}` |
| File lớn / hàng triệu dòng | Upload (presigned URL) → staging → job streaming | `202` + tiến trình |
Ngưỡng điều chỉnh theo SLO; nguyên tắc: **không giữ kết nối HTTP cho việc dài**.

### 2. Hợp đồng API
```
POST /v1/cases:bulkApprove        Idempotency-Key: <uuid>
{ "ids": [...], "comment": "..." }
→ 200 (đồng bộ) { "results":[{"id":"..","status":"ok"},{"id":"..","status":"error","error":{"code":"CASE_ALREADY_CLOSED","detail":"..."}}],
                  "summary":{"total":120,"ok":118,"failed":2} }
→ 202 (bất đồng bộ) { "jobId":"...", "statusUrl":"/v1/jobs/..." }

GET  /v1/jobs/{id}   → { state: QUEUED|RUNNING|SUCCEEDED|PARTIAL|FAILED|CANCELED,
                          progress:{total,processed,ok,failed}, startedAt, updatedAt, resultUrl? }
GET  /v1/jobs/{id}/events   (SSE: progress, item-error, done)
GET  /v1/jobs/{id}/results?cursor=...   (kết quả/lỗi từng dòng, phân trang)
POST /v1/jobs/{id}:cancel
POST /v1/jobs/{id}:retryFailed
```
Quy tắc: **partial success là trạng thái hợp lệ** (`PARTIAL`), không phải lỗi; mọi mục có kết quả riêng; `Idempotency-Key` bắt buộc cho lệnh có side-effect; giới hạn số mục/kích thước; quyền kiểm **từng mục** (người dùng chỉ thao tác được mục mình có quyền, mục khác báo `FORBIDDEN` trong kết quả).

### 3. Cấu trúc xử lý phía service
1. **Nhận & ghi nhận**: lưu `job` + danh sách mục (hoặc tham chiếu file) trong một transaction; trả `202` ngay.
2. **Worker** lấy job bằng `FOR UPDATE SKIP LOCKED` + lease/heartbeat (thu hồi khi worker chết).
3. **Chia chunk** (vd 100–1.000 mục/chunk): mỗi chunk một transaction → lỗi một chunk không huỷ cả job; ghi checkpoint (`last_processed_index`) để tiếp tục sau sự cố.
4. **Song song có giới hạn**: worker pool cố định (hoặc semaphore); tôn trọng giới hạn của upstream (rate limit, bulkhead); backpressure bằng hàng đợi có kích thước giới hạn.
5. **Idempotent theo mục**: kết quả mỗi mục lưu theo `(job_id, item_key)`; xử lý lại bỏ qua mục đã `ok`.
6. **Lỗi theo mục**: phân loại (validation/domain/transient); transient retry có backoff, còn lại ghi lỗi kèm `code` + `pointer` (dòng/cột) rồi đi tiếp.
7. **Hoàn tất**: tổng hợp `summary`, phát event `job.completed.v1` (qua outbox), thông báo cho người dùng; giữ kết quả theo TTL.
Mẫu bảng, thuật toán chunk, streaming file: `references/batch-patterns.md`.

### 4. Import file lớn (CSV/Excel)
- Upload trực tiếp lên object storage bằng presigned URL (không đi qua service); service chỉ nhận tham chiếu.
- **Streaming parse** (không nạp cả file vào RAM): CSV theo dòng; Excel dùng SAX/streaming reader.
- **Staging**: nạp vào bảng staging bằng `COPY`, validate bằng SQL tập hợp (kiểu, bắt buộc, trùng, khoá ngoại), đánh dấu lỗi từng dòng → người dùng xem trước (dry-run) → xác nhận → merge vào bảng thật trong chunk.
- Báo cáo lỗi tải về được (CSV: số dòng, cột, mã lỗi, thông điệp, giá trị gốc) để sửa và nạp lại **chỉ các dòng lỗi**.
- Nếu môi trường có engine validate/migrate riêng (ví dụ runtime Rust cho Excel/CSV), service Java/Go chỉ điều phối job và nhận kết quả — không tự viết lại logic parse nặng.

### 5. Export file lớn
Job bất đồng bộ → ghi stream ra object storage (CSV/XLSX streaming, nén) → trả link tải có hạn (`resultUrl`, presigned, TTL ngắn) → thông báo khi xong. Đọc dữ liệu bằng cursor/keyset, không `OFFSET`, không nạp cả tập.

### 6. UI cho batch
- Chọn nhiều: "chọn trang này" khác "chọn tất cả N kết quả" (gửi *bộ lọc* + danh sách loại trừ thay vì N id khi N lớn; server giải ra tập mục tại thời điểm chạy và chốt snapshot).
- Xác nhận trước khi chạy: nêu số lượng + tác động; hành động nguy hiểm cần xác nhận rõ.
- Tiến trình: thanh tiến độ + đếm ok/lỗi theo thời gian thực (SSE), cho **rời trang** (job tiếp tục), thông báo khi xong, nút Huỷ.
- Kết quả: bảng lỗi theo dòng (lọc "chỉ lỗi"), tải báo cáo, nút "Thử lại các dòng lỗi".
- Không khoá giao diện trong lúc chạy; không mất kết quả khi tải lại trang (đọc lại từ `jobId` trong URL).
Chi tiết giao diện: `clean-responsive-ui/references/ui-patterns.md` (mục 5).

### 7. Những lỗi thiết kế hay gặp
Giữ HTTP request nhiều phút; một transaction cho cả triệu dòng; nạp cả file vào RAM; "tất cả hoặc không gì" khi người dùng cần biết dòng nào hỏng; không idempotent nên bấm lại sinh trùng; N id dài trong URL/body khi chọn tất cả; worker không lease nên job treo mãi; không giới hạn đồng thời làm sập upstream; không TTL cho kết quả job.

### 8. Checklist
- [ ] Ngưỡng chọn đồng bộ/bất đồng bộ rõ ràng; `202` + job + SSE
- [ ] Partial success theo mục; có `retryFailed`
- [ ] Idempotency-Key + idempotent theo mục; checkpoint theo chunk
- [ ] Streaming (không phình RAM); backpressure; giới hạn đồng thời
- [ ] Staging + dry-run cho import; báo cáo lỗi tải được
- [ ] Quyền kiểm từng mục; audit log cho thao tác hàng loạt
- [ ] UI: tiến trình, huỷ, rời trang được, kết quả từng dòng


### Mẫu triển khai batch

#### Mục lục
1. Schema job & mục
2. Vòng lặp worker (giả mã)
3. Chunk size & song song
4. Streaming import với staging
5. Retry dòng lỗi
6. Huỷ & timeout
7. Kiểm thử

#### 1. Schema (PostgreSQL)
```sql
CREATE TABLE job (
  id uuid PRIMARY KEY, type text NOT NULL, state text NOT NULL,
  created_by text NOT NULL, params jsonb NOT NULL,
  total int, processed int NOT NULL DEFAULT 0, ok int NOT NULL DEFAULT 0, failed int NOT NULL DEFAULT 0,
  worker text, locked_at timestamptz, cancel_requested boolean NOT NULL DEFAULT false,
  created_at timestamptz NOT NULL DEFAULT now(), updated_at timestamptz NOT NULL DEFAULT now(),
  expires_at timestamptz NOT NULL
);
CREATE INDEX job_queue ON job (created_at) WHERE state = 'QUEUED';

CREATE TABLE job_item (
  job_id uuid NOT NULL REFERENCES job(id) ON DELETE CASCADE,
  seq int NOT NULL, item_key text NOT NULL,
  status text NOT NULL DEFAULT 'PENDING',      -- PENDING|OK|ERROR
  error_code text, error_detail text, error_pointer text,
  PRIMARY KEY (job_id, seq)
);
CREATE INDEX job_item_pending ON job_item (job_id, seq) WHERE status = 'PENDING';
CREATE INDEX job_item_errors  ON job_item (job_id, seq) WHERE status = 'ERROR';
```
Dữ liệu lớn (hàng triệu dòng) → partition `job_item` theo `job_id` hash hoặc lưu kết quả ở object storage và chỉ giữ tổng hợp trong DB.

#### 2. Vòng lặp worker (giả mã)
```
loop:
  job = claim_job()                  # FOR UPDATE SKIP LOCKED + lease
  if none: sleep(backoff); continue
  while true:
    if job.cancel_requested: finish(CANCELED); break
    chunk = SELECT ... FROM job_item WHERE job_id=? AND status='PENDING' ORDER BY seq LIMIT :chunk
    if chunk.empty: finish(summary→ SUCCEEDED | PARTIAL | FAILED); break
    results = process_parallel(chunk, concurrency=C)      # mỗi mục trả Result, không ném
    BEGIN
      UPDATE job_item ... (ok/error theo mục)
      UPDATE job SET processed=processed+n, ok=ok+a, failed=failed+b, updated_at=now()
    COMMIT
    heartbeat(job)                    # gia hạn lease
    publish_progress(job)             # SSE/outbox, giới hạn tần suất (≤ 1–2 lần/giây)
```
`process_parallel`: semaphore giới hạn C; mỗi mục có timeout; lỗi mục → `Result::Err`, không làm sập chunk; lỗi hạ tầng (DB mất kết nối) → nhả lease, job quay lại hàng đợi, checkpoint nằm ở `job_item.status` nên tự tiếp tục.

#### 3. Chunk size & song song
- Chunk: 100–1.000 mục (mục nặng → nhỏ hơn). Cân bằng: chunk nhỏ → commit nhiều, cập nhật tiến trình mượt; chunk lớn → ít overhead nhưng mất nhiều khi lỗi.
- Song song C: bắt đầu bằng min(số core, giới hạn upstream) rồi đo; nếu mục I/O-bound, C có thể cao hơn (virtual threads/goroutine) nhưng bị chặn bởi bulkhead/rate limit của upstream.
- Giới hạn toàn hệ thống: số job RUNNING đồng thời mỗi loại/tenant; hàng đợi công bằng giữa tenant (round-robin) để job lớn không bỏ đói job nhỏ.

#### 4. Streaming import với staging
```
1. Client xin presigned URL → upload thẳng lên object storage
2. POST /imports { fileRef, mapping } → 202 + jobId
3. Worker: stream đọc file → COPY vào staging_<jobId> theo khối (không giữ cả file trong RAM)
4. Validate bằng SQL tập hợp:
     UPDATE staging SET err = 'REQUIRED:name' WHERE name IS NULL OR name = '';
     UPDATE staging s SET err='DUPLICATE' FROM (SELECT key FROM staging GROUP BY key HAVING count(*)>1) d WHERE s.key=d.key;
     UPDATE staging s SET err='FK:case' WHERE NOT EXISTS (SELECT 1 FROM cases c WHERE c.id = s.case_id);
5. Trạng thái AWAITING_CONFIRMATION: trả summary (hợp lệ/lỗi) + báo cáo lỗi → người dùng xác nhận
6. Merge dòng hợp lệ vào bảng thật theo chunk (INSERT ... SELECT ... ON CONFLICT ...), ghi kết quả từng dòng
7. Dọn staging theo TTL
```
Validate theo cột/dòng dùng kiểu và quy tắc dùng chung với UI (schema trong `contracts/`) để lỗi thông báo thống nhất.

#### 5. Retry dòng lỗi
`POST /jobs/{id}:retryFailed` tạo **job con** (tham chiếu `parent_job_id`) chỉ chứa mục `ERROR` có lỗi retry-được (`transient`) hoặc mục người dùng đã sửa dữ liệu nguồn; không chạy lại mục `OK`. Idempotent theo `(job_id, item_key)`.

#### 6. Huỷ & timeout
Huỷ = đặt `cancel_requested`; worker kiểm tra giữa các chunk (huỷ "mềm"), không bỏ dở giữa chunk. Mục đã `OK` giữ nguyên (không rollback) trừ khi nghiệp vụ có hành động bù được khai báo. Job quá hạn (`expires_at`) tự `FAILED(TIMEOUT)`; kết quả dọn theo TTL.

#### 7. Kiểm thử
- Kill worker giữa chunk → job tiếp tục, không trùng, không mất.
- Gửi cùng `Idempotency-Key` hai lần → một job.
- 1 triệu dòng giả lập → bộ nhớ phẳng (kiểm heap), thông lượng đạt ngân sách.
- Mục lỗi ngẫu nhiên 5% → `PARTIAL`, báo cáo lỗi đúng dòng/cột, retryFailed chỉ chạy dòng lỗi.
- Upstream chậm/429 → worker giảm tốc (backpressure), không sập upstream.


---


## Chọn Pattern & Thuật toán đúng chỗ

> **Phạm vi áp dụng:** Chọn và áp dụng đúng design pattern, pattern phân tán và thuật toán/cấu trúc dữ liệu để tối ưu mã nguồn cho microservice và microfrontend BPMP — Strategy/State/Chain/Specification/Builder/Adapter, Saga/Outbox/CQRS/BFF/Circuit Breaker/Strangler, frontend patterns (compound, headless, state machine, observer), và thuật toán (hash/set/map, heap, trie, sliding window, token bucket, LRU, bloom filter, topological sort, diff, consistent hashing). Áp dụng khi người dùng hỏi nên dùng pattern nào, refactor if/else dài, code lặp, tối ưu độ phức tạp thuật toán, chọn cấu trúc dữ liệu, rate limit, cache, tìm kiếm/lọc/sắp xếp lớn, hoặc review code "rối" — kể cả khi họ không nêu tên pattern.

Pattern là **thuốc cho một triệu chứng cụ thể**, không phải đồ trang trí. Quy trình: (1) gọi tên triệu chứng, (2) chọn pattern nhỏ nhất giải quyết nó, (3) kiểm lại bằng câu hỏi "code có đơn giản và dễ test hơn không?". Nếu không → bỏ pattern. Ưu tiên hàm thuần + kiểu dữ liệu tốt trước khi thêm lớp trừu tượng.

### 1. Triệu chứng → Pattern (cấp mã nguồn)
| Triệu chứng | Pattern | Ghi chú triển khai |
|---|---|---|
| `if/else`/`switch` dài chọn thuật toán theo loại | **Strategy** (map `key → hàm/handler`) | Java: `Map<Type, Handler>` hoặc sealed + `switch`; Go: map hàm; Rust: enum + `match` hoặc trait object |
| Hành vi đổi theo trạng thái, nhiều cờ boolean | **State / State machine** | Chuyển trạng thái hợp lệ định nghĩa tường minh; trạng thái bất hợp lệ không biểu diễn được (enum/sealed). Frontend: XState/reducer |
| Chuỗi kiểm tra/xử lý nối tiếp, có thể chen thêm bước | **Chain of Responsibility / Pipeline / Middleware** | Mỗi bước trả `Result`; dừng sớm khi lỗi |
| Điều kiện nghiệp vụ tổ hợp (AND/OR/NOT) | **Specification** | Kết hợp được, test riêng từng điều kiện, tái dùng làm filter SQL |
| Tạo đối tượng nhiều tham số tuỳ chọn, bất biến | **Builder** / named args / `record` + `with` | Validate ở `build()` trả `Result` |
| Tích hợp hệ thống ngoài/engine có mô hình khác | **Adapter / Anti-Corruption Layer** | Một chỗ duy nhất dịch mô hình (xem `microservice-loose-coupling`) |
| Cắt ngang (log, trace, quyền, retry) lặp ở nhiều nơi | **Decorator / AOP / middleware** | Java: Spring AOP/Interceptor; Go: handler wrapper; Rust: `tower::Layer` |
| Tạo họ đối tượng theo cấu hình | **Factory** (đăng ký theo key) | Tránh `new` rải rác; dễ mock |
| Nhiều bên cần phản ứng với sự kiện | **Observer / Event** | Trong tiến trình: event bus nội bộ; liên service: event Kafka qua outbox |
| Thao tác cần hoàn tác/lịch sử | **Command (+ Memento)** | Hữu ích cho "Hoàn tác" ở UI và audit |
| Cấu trúc cây/đệ quy (menu, org, rule) | **Composite** + **Visitor** | Duyệt không đệ quy sâu nếu cây lớn (dùng stack tường minh) |
| Logic lặp ở các service/ngôn ngữ | Dùng **contract + sinh mã**, không dùng kế thừa chung | Tránh shared lib chứa nghiệp vụ |
Cạm bẫy: Singleton giữ trạng thái; kế thừa sâu; Factory/Strategy cho đúng một biến thể; trừu tượng hoá khi mới có 1 nơi dùng.

### 2. Triệu chứng → Pattern (phân tán)
| Triệu chứng | Pattern |
|---|---|
| Ghi DB + phát event không đồng bộ được | **Transactional Outbox** (+ Inbox dedup) |
| Nhiều service cần nhất quán, có bước bù | **Saga** (orchestration khi phức tạp; dùng engine BPMP cho quy trình dài hạn) |
| Đọc/ghi có yêu cầu khác nhau, màn hình tổng hợp | **CQRS nhẹ** + projection/read model |
| UI cần ghép dữ liệu nhiều nguồn | **BFF / API Composition** |
| Upstream chậm/lỗi lan truyền | **Circuit Breaker + Bulkhead + Timeout + Retry-jitter** |
| Di chuyển dần khỏi hệ thống cũ | **Strangler Fig** (route từng phần sang service/remote mới) |
| Payload quá lớn đi qua hàng đợi | **Claim Check** (đẩy file lên storage, gửi tham chiếu) |
| Phân tải + gom kết quả | **Scatter-Gather** với deadline chung + trả phần thành công |
| Cùng yêu cầu gửi lại | **Idempotent Receiver / Idempotency-Key** |
| Quá tải | **Load Shedding / Rate Limiting / Backpressure** |
| Cần audit đầy đủ & tái dựng trạng thái | **Event Sourcing** — chỉ khi thật sự cần; chi phí vận hành cao |
Chi tiết, ví dụ và đánh đổi: `references/pattern-catalog.md`.

### 3. Frontend patterns
| Triệu chứng | Pattern |
|---|---|
| Component nhiều prop cờ | **Compound components + slots** |
| Cần hành vi + a11y, tự quyết style | **Headless component / hook** (Radix, React Aria) |
| Logic UI nhiều trạng thái (wizard, upload) | **State machine** (XState/`useReducer`) |
| Dữ liệu server lặp ở nhiều nơi | **Query cache** (TanStack Query) làm nguồn duy nhất |
| Trộn logic và hiển thị | **Hook/Container–Presenter** (logic ở hook, UI thuần) |
| Giao tiếp giữa các remote | **Typed event bus / URL state** |
| Lỗi cục bộ không được sập cả trang | **Error Boundary** theo vùng |
| Danh sách/đồ thị lớn | **Virtualization**, **windowing** |

### 4. Triệu chứng → Thuật toán / cấu trúc dữ liệu
| Bài toán | Chọn | Độ phức tạp / ghi chú |
|---|---|---|
| Tìm/khớp theo khoá, loại trùng | `HashMap/HashSet` | O(1) trung bình; thay vòng lặp lồng O(n²) |
| Join hai tập trong bộ nhớ | Dựng map từ tập nhỏ, duyệt tập lớn | O(n+m) thay vì O(n·m) |
| Top-K, hàng đợi ưu tiên, lập lịch | Heap (`PriorityQueue`, `BinaryHeap`) | O(n log k) |
| Tìm theo tiền tố, gợi ý, định tuyến đường dẫn | Trie / radix tree | O(độ dài khoá) |
| Cửa sổ trượt (rate, thống kê gần đây) | Sliding window / deque đơn điệu | O(n) |
| Giới hạn tốc độ | Token bucket / leaky bucket; sliding-window-counter (Redis) | O(1) mỗi request |
| Cache có giới hạn | LRU (map + danh sách liên kết) / TinyLFU | O(1) |
| Kiểm tra "chắc chắn không có" rẻ | Bloom filter | tiết kiệm tra cứu DB; có false positive |
| Phụ thuộc workflow/DAG, thứ tự build | Sắp xếp topo (Kahn) + phát hiện chu trình | O(V+E) |
| Phân phối khoá theo nút khi scale | Consistent hashing / rendezvous | giảm xáo trộn khi thêm/bớt nút |
| So sánh danh sách (diff, đồng bộ) | Duyệt hai con trỏ trên danh sách đã sắp; hash theo khoá | O(n) |
| Tìm kiếm trong dữ liệu đã sắp | Binary search / index B-tree | O(log n) |
| Khoảng thời gian chồng lấn | Sắp theo start + quét, interval tree | O(n log n) |
| Xử lý chuỗi lớn | Duyệt một lượt, tránh nối chuỗi trong vòng lặp (`StringBuilder`/`strings.Builder`) | tránh O(n²) |
| Sắp xếp ổn định nhiều khoá | Sort một lần với comparator tổ hợp | không sort lặp |
Quy tắc: **đo trước**; ưu tiên đổi cấu trúc dữ liệu/độ phức tạp (hiệu quả lớn) trước khi vi tối ưu; để DB làm việc của DB (lọc, sắp, tổng hợp) thay vì kéo dữ liệu về xử lý trong ứng dụng. Mã mẫu: `references/algorithms.md`.

### 5. Cách trả lời khi được nhờ "áp dụng pattern/thuật toán"
1. Nêu **triệu chứng** quan sát được trong code (không nêu pattern trước).
2. Đề xuất pattern/thuật toán tối thiểu + lý do + **đánh đổi**.
3. Cho mã trước/sau ngắn gọn bằng ngôn ngữ của người dùng; kiểm: đơn giản hơn? test dễ hơn? nhanh hơn (đo)?
4. Nếu pattern không đáng — nói thẳng và giữ giải pháp đơn giản.


### Mẫu thuật toán thường dùng (giả mã/ngắn gọn)

#### Mục lục
1. Join trong bộ nhớ bằng map
2. Token bucket
3. LRU cache
4. Sắp xếp topo (Kahn) + phát hiện chu trình
5. Sliding window rate limit (Redis)
6. Diff hai danh sách theo khoá
7. Chọn cấu trúc theo khối lượng

#### 1. Join bằng map
```ts
// O(n+m) thay cho O(n*m)
const byId = new Map(users.map(u => [u.id, u]));
const rows = orders.flatMap(o => { const u = byId.get(o.userId); return u ? [{ ...o, userName: u.name }] : []; });
// phần tử không khớp phải được xử lý có chủ đích (ghi nhận, không bỏ im lặng)
```

#### 2. Token bucket
```
state: tokens (≤ capacity), last_refill
allow(cost=1):
  now = clock(); tokens = min(capacity, tokens + (now-last_refill)*rate); last_refill = now
  if tokens >= cost: tokens -= cost; return true
  return false  (kèm Retry-After = (cost - tokens)/rate)
```
Cho phép bùng nổ ngắn (capacity) nhưng giữ tốc độ trung bình (rate). Phân tán: Lua script trong Redis để thao tác nguyên tử.

#### 3. LRU cache
Map + danh sách liên kết đôi: `get` → chuyển lên đầu; `put` → thêm đầu, vượt `capacity` thì loại cuối. O(1). Dùng thư viện đã kiểm chứng (Caffeine/`moka`/`hashicorp/golang-lru`) trong sản phẩm; Caffeine/moka dùng TinyLFU cho tỉ lệ trúng cao hơn. Luôn có giới hạn kích thước + TTL.

#### 4. Sắp xếp topo (Kahn)
```
indeg[v] = số cạnh vào; queue = các v có indeg=0
order = []
while queue: v = pop; order += v; for w in adj[v]: if --indeg[w]==0: push w
if len(order) < |V|: có chu trình → trả lỗi liệt kê các đỉnh còn lại
```
Dùng cho thứ tự phụ thuộc bước workflow, thứ tự migration, thứ tự build remote. Trả `Result` (chu trình là lỗi dự đoán được, không ném exception).

#### 5. Sliding window counter (Redis)
```
key = rl:{subject}:{windowStart}
INCR current; EXPIRE 2*window
count = current + prev * (1 - elapsedFraction)   # xấp xỉ cửa sổ trượt, O(1), ít bộ nhớ
allow if count <= limit
```
Chấp nhận sai số nhỏ để đổi lấy O(1) và không lưu từng request.

#### 6. Diff hai danh sách theo khoá
```
A, B → map theo khoá
toCreate = B \ A, toDelete = A \ B, toUpdate = {k ∈ A∩B | hash(A[k]) ≠ hash(B[k])}
```
Áp dụng đồng bộ dữ liệu, so sánh cấu hình, phát hiện thay đổi khi import; xử lý theo lô.

#### 7. Chọn cấu trúc theo khối lượng
| Quy mô | Gợi ý |
|---|---|
| ≤ vài nghìn phần tử | Mảng + tìm tuyến tính vẫn ổn; ưu tiên dễ đọc |
| vài chục nghìn – triệu, tra cứu nhiều | Map/Set, chỉ mục theo khoá |
| Lớn hơn RAM | Đẩy xuống DB/engine (SQL, index), hoặc streaming + external sort |
| Dữ liệu xấp xỉ chấp nhận được | Bloom filter, HyperLogLog (đếm khác biệt), Count-Min (tần suất) |
Luôn đo với dữ liệu thực tế (hoặc sát thực) trước khi chọn; ghi lại giả định kích thước trong comment/ADR.


### Danh mục pattern phân tán — khi nào dùng, đánh đổi

#### Mục lục
1. Outbox + Inbox
2. Saga
3. CQRS nhẹ / Projection
4. BFF / API Composition
5. Circuit Breaker, Bulkhead
6. Strangler Fig
7. Claim Check
8. Event Sourcing (cân nhắc kỹ)
9. Bảng chọn nhanh

#### 1. Outbox + Inbox
- Dùng khi: ghi DB và phát event phải nhất quán. Đánh đổi: thêm bảng/relay, độ trễ nhỏ; đổi lại không mất/không phát đôi event.
- Chi tiết: `microservice-loose-coupling/references/messaging-and-resilience.md`.

#### 2. Saga
- Choreography: mỗi service nghe event rồi phản ứng. Đơn giản với ≤ 3 bước, khó theo dõi khi nhiều nhánh.
- Orchestration: một điều phối viên giữ trạng thái; dễ quan sát/bù trừ, thêm một thành phần. Với quy trình dài hạn có người tham gia, dùng engine workflow của BPMP thay vì tự viết.
- Luôn có hành động bù idempotent, timeout từng bước, trạng thái cuối rõ ràng.

#### 3. CQRS nhẹ / Projection
- Tách model ghi (chuẩn hoá, bất biến nghiệp vụ) và model đọc (phẳng, theo màn hình), đồng bộ bằng event.
- Đánh đổi: nhất quán cuối cùng, thêm pipeline; đổi lại truy vấn nhanh, không join xuyên service.
- Bắt đầu bằng một projection cho màn hình nóng nhất, không áp dụng toàn hệ thống.

#### 4. BFF / API Composition
- Một lớp mỏng cho mỗi ứng dụng UI, gộp/biến đổi dữ liệu, gọi song song, trả phần thiếu có đánh dấu.
- Không chứa nghiệp vụ; không thành "gateway thần thánh". Thuộc team UI để thay đổi theo màn hình nhanh.

#### 5. Circuit Breaker, Bulkhead
- Breaker: đóng → mở khi tỉ lệ lỗi/chậm vượt ngưỡng trong cửa sổ → nửa mở thử vài request. Khi mở trả fallback trung thực.
- Bulkhead: cô lập tài nguyên (pool/semaphore) theo upstream.
- Đo: số lần mở breaker, tỉ lệ fallback, độ sâu hàng đợi bulkhead.

#### 6. Strangler Fig
- Đặt lớp định tuyến (gateway/shell) trước hệ thống cũ; chuyển từng route/chức năng sang service/remote mới; so sánh kết quả (shadow/dual-run) trước khi chuyển; tắt phần cũ khi lưu lượng về 0.
- Áp dụng cho cả backend (route theo path/tenant) và frontend (shell nạp remote mới thay màn hình cũ).

#### 7. Claim Check
- Lưu payload lớn ở object storage, gửi tham chiếu + checksum qua hàng đợi/event. Giữ message nhỏ, tránh vượt giới hạn broker, giảm băng thông.

#### 8. Event Sourcing (cân nhắc kỹ)
- Chỉ khi cần tái dựng lịch sử/audit chặt chẽ hoặc phân tích theo thời gian là lõi nghiệp vụ. Chi phí: versioning event, snapshot, truy vấn phức tạp. Phần lớn nhu cầu audit đáp ứng được bằng bảng audit + outbox.

#### 9. Bảng chọn nhanh
| Câu hỏi | Trả lời → Pattern |
|---|---|
| Cần nhất quán nhiều service? | Có → Saga/engine; Không → Event + eventual consistency |
| Màn hình cần > 2 nguồn? | Projection (nóng) hoặc BFF (nguội) |
| Upstream hay chậm? | Timeout + Breaker + Bulkhead + fallback `stale` |
| Thay hệ thống cũ? | Strangler + shadow run |
| Message lớn? | Claim Check |
| Cần phát event sau ghi? | Outbox |

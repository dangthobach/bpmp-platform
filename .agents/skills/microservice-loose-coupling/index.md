
# Microservice Loose Coupling

> **Phạm vi áp dụng:** Thiết kế và triển khai microservice loose coupling quanh BPMP Platform — contract-first (OpenAPI/Protobuf/AsyncAPI), transactional outbox/inbox, idempotency, saga, anti-corruption layer tới workflow engine, versioning tương thích ngược, resilience (timeout, retry jitter, circuit breaker, bulkhead), consumer-driven contract test. Áp dụng mỗi khi người dùng nói về tách service, ranh giới service, giao tiếp giữa service, Kafka event, REST/gRPC API, tích hợp S2S, gateway, projection, "loose couple", "coupling", "service mới", hoặc nhờ review kiến trúc backend — kể cả khi họ chỉ hỏi "nên gọi service kia thế nào".

Coupling xuất hiện ở bốn chỗ: **dữ liệu** (chung DB), **thời gian** (gọi đồng bộ dây chuyền), **kiểu** (chung class/DTO), **triển khai** (phải deploy cùng nhau). Tài liệu này triệt từng loại.

## 1. Chọn kiểu giao tiếp (quyết định đầu tiên)
| Tình huống | Chọn | Lý do |
|---|---|---|
| Cần câu trả lời ngay để tiếp tục (query) | HTTP/gRPC đồng bộ + timeout + cache | Đơn giản; nhưng chỉ 1 hop, tránh chuỗi gọi |
| Thông báo "việc đã xảy ra" | Event (Kafka) qua outbox | Tách thời gian; consumer tự quyết |
| Lệnh có side-effect, có thể lâu | Command → `202 Accepted` + job/event kết quả | Không giữ kết nối; xem `batch-bulk-operations` |
| UI cần dữ liệu ghép từ nhiều service | Projection/read model hoặc BFF | Không để UI gọi N service (xem `perf-db-network`) |
| Cần nhất quán nhiều service | Saga (choreography nếu ≤ 3 bước đơn giản, orchestration khi nhiều nhánh/bù trừ) | Không dùng 2PC |

Quy tắc: **tối đa 1 hop đồng bộ trong đường găng của request người dùng**. Hai hop trở lên → cân nhắc projection hoặc event.

## 2. Contract-first
1. Viết contract trong `contracts/` (OpenAPI cho REST, `.proto` cho gRPC, AsyncAPI cho event).
2. Sinh server stub/client/DTO từ contract; code tay chỉ nằm ở handler và adapter.
3. CI chạy breaking-change check. Quy tắc tương thích: *thêm* field tuỳ chọn = ok; *đổi nghĩa/xoá/đổi kiểu/siết validation* = breaking → `v2` song song, có kế hoạch tắt `v1`.
4. Consumer tolerant reader: bỏ qua field lạ, không crash khi enum có giá trị mới (có nhánh `UNKNOWN`).
5. Contract test từ phía consumer (Pact hoặc schema-diff) cho mọi tích hợp công khai.

## 3. Dữ liệu: mỗi service sở hữu dữ liệu của mình
- Cấm truy cập DB của service khác (kể cả read-only qua view). Cần dữ liệu → API hoặc nhận event dựng **bản sao cục bộ chỉ chứa field mình cần** (local replica / projection).
- Tham chiếu chéo service bằng ID + snapshot tối thiểu (tên hiển thị), không FK xuyên service.
- Migration forward-only, tương thích hai phiên bản (expand → migrate → contract) để deploy không cần downtime.

## 4. Outbox / Inbox / Idempotency (bộ ba bắt buộc cho event)
- **Outbox**: ghi state + bản ghi event cùng một transaction local; relay (poller hoặc CDC/Debezium) đẩy lên Kafka. Không bao giờ "ghi DB rồi publish" trong hai bước rời.
- **Inbox/dedup**: consumer ghi `(consumer, event_id)` vào bảng dedup cùng transaction với xử lý → xử lý lại cùng event vô hại (at-least-once + idempotent = hiệu quả exactly-once).
- **Idempotency-Key** cho mọi command HTTP có side-effect: lưu `(key, hash(request), response)` TTL 24h; cùng key khác body → 422.
- Key partition Kafka = aggregate id để giữ thứ tự theo thực thể.
- Poison message: retry có backoff → dead-letter topic kèm lý do + cách replay; alert theo độ sâu DLQ.

Chi tiết cài đặt theo ngôn ngữ và sơ đồ: `references/messaging-and-resilience.md`.

## 5. Anti-Corruption Layer với BPMP engine và hệ thống ngoài
- Mọi lời gọi engine/hệ thống legacy đi qua **một adapter** (`engineclient/`) dịch mô hình ngoài ↔ ngôn ngữ domain của service. Domain không import kiểu của engine.
- Adapter chịu trách nhiệm: map lỗi sang kiểu lỗi domain, timeout, retry an toàn (chỉ với thao tác idempotent), circuit breaker, ghi metric theo upstream.
- Khi engine/hệ thống ngoài đổi, chỉ adapter đổi — đó là phép thử loose coupling.

## 6. Resilience tối thiểu cho mọi lời gọi ra ngoài
1. **Timeout** có ngân sách tổng (deadline propagation): service nhận deadline từ caller và trừ dần; không đặt timeout lớn hơn caller.
2. **Retry** chỉ khi idempotent và lỗi tạm thời (5xx/timeout/429); exponential backoff + full jitter; tối đa 2–3 lần; tôn trọng `Retry-After`.
3. **Circuit breaker** theo upstream; khi mở → trả fallback hợp lệ (cache cũ, giá trị mặc định đã đánh dấu `stale`) thay vì lỗi.
4. **Bulkhead**: pool/semaphore riêng cho từng upstream để một upstream chậm không nuốt hết thread/connection.
5. **Load shedding**: quá tải thì từ chối sớm (`503` + `Retry-After`) thay vì xếp hàng vô hạn.
6. **Health**: tách `liveness` (process sống) và `readiness` (phụ thuộc cốt lõi sẵn sàng); không để readiness phụ thuộc upstream không thiết yếu.

## 7. Bảo mật service-to-service
mTLS hoặc workload identity (SPIFFE/service mesh) + token có `aud` đúng service; scope tối thiểu; kiểm quyền ở service sở hữu tài nguyên, không tin header "user-id" thô từ gateway nếu không ký.

## 8. Dấu hiệu coupling cần sửa ngay
- Hai service phải deploy cùng lúc; shared library chứa entity/DTO nghiệp vụ; một service import repository của service khác; bảng dùng chung; chuỗi gọi đồng bộ ≥ 3 hop; event mang "lệnh" (`DoX`) thay vì "sự kiện" (`XDone`); consumer cần biết nội bộ producer để hiểu payload.
Khi phát hiện, nêu rõ dấu hiệu, tác động, và phương án sửa nhỏ nhất.

## 9. Mẫu đầu ra khi thiết kế một service mới
Trả về theo thứ tự: (1) trách nhiệm + dữ liệu sở hữu, (2) contract (API + event), (3) tương tác đồng bộ/bất đồng bộ kèm lý do, (4) lược đồ DB + migration, (5) xử lý lỗi & resilience, (6) cấu trúc thư mục (theo `bpmp-mfe-blueprint/references/repo-structure.md`), (7) kế hoạch test.

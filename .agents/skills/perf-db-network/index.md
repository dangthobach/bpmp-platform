
# Performance: Database · Network · Memory

> **Phạm vi áp dụng:** Tối ưu hiệu năng toàn tuyến cho microfrontend/microservice BPMP — tối ưu PostgreSQL (index, EXPLAIN, keyset pagination, N+1, batch/COPY, partition, projection/read model), giảm round-trip mạng (BFF, endpoint tổng hợp, batch API, HTTP/2-3, gRPC, ETag/cache, DataLoader), cache nhiều tầng (Redis, HTTP, TanStack Query), tối ưu bộ nhớ và bundle. Áp dụng khi người dùng nói chậm, hiệu năng, latency, throughput, tối ưu SQL/query, index, N+1, cache, Redis, giảm số lần gọi API, bộ nhớ/memory leak, bundle size, Core Web Vitals, hoặc muốn thiết kế endpoint/màn hình "nhanh" — kể cả khi họ chưa đo được nút thắt.

Quy trình bất biến: **Đo → Tìm nút thắt → Sửa một thứ → Đo lại**. Nhưng thiết kế sẵn những mẫu rẻ (batch, keyset, projection, cache có hiệu lực) để khỏi phải vá muộn.

## 1. Ngân sách (đặt trước khi tối ưu)
| Lớp | Mục tiêu tham chiếu |
|---|---|
| API đọc (p95) | ≤ 200 ms; truy vấn đơn ≤ 20–50 ms |
| API ghi (p95) | ≤ 300–500 ms |
| Số request để dựng một màn hình | 1 (tối đa 2–3, song song) |
| LCP / INP / CLS | ≤ 2.5 s / ≤ 200 ms / ≤ 0.1 |
| JS ban đầu của shell | ≤ ~150 KB gzip |
Ngân sách là cổng CI/alert, không phải khẩu hiệu. Con số cụ thể điều chỉnh theo SLO thực của hệ thống.

## 2. Database (PostgreSQL) — thứ tự kiểm tra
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

## 3. Giảm round-trip mạng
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

## 4. Cache nhiều tầng (và cách giữ đúng)
Trình duyệt (HTTP cache + TanStack Query) → CDN (asset băm, manifest no-cache) → BFF/service (Redis) → DB. Mỗi tầng cần: **khoá rõ ràng**, **TTL có lý do**, **chiến lược vô hiệu** (event-driven invalidation theo aggregate id hoặc version trong khoá), **chống cache stampede** (single-flight/lock, TTL jitter, stale-while-revalidate), **cache âm** có TTL ngắn. Không cache dữ liệu phụ thuộc quyền người dùng ở tầng chia sẻ nếu khoá không chứa chủ thể phân quyền. Khi cache lỗi → đọc nguồn, không làm hỏng request.

## 5. Bộ nhớ & CPU
- **Streaming** thay vì nạp cả tập: đọc/ghi file, export, truy vấn lớn qua cursor/`Flux`/iterator; kích thước chunk cố định, bộ đệm có giới hạn (backpressure).
- Tránh giữ tham chiếu thừa: cache có giới hạn (LRU/TTL), listener/timer được dọn, map/slice cấp phát trước (`with_capacity`/`make(..., n)`), tái dùng buffer (`sync.Pool`, object pool có chủ đích).
- Java: tránh boxing trong vòng nóng, `record`/giá trị nhỏ, chọn GC theo mục tiêu (ZGC/G1), virtual threads cho I/O; kiểm rò rỉ bằng heap dump/JFR.
- Go: pprof (CPU, heap, goroutine), tránh goroutine leak, giảm cấp phát ở đường nóng (kiểm bằng `-benchmem`).
- Rust: tránh `clone` thừa, dùng `Cow`/`Bytes`, `SmallVec` khi hợp lý; đo bằng `criterion` + `dhat`/`heaptrack`.
- Frontend: tách chunk theo route/remote, import theo tên, ảnh định dạng hiện đại + kích thước đúng, virtualization, React Compiler thay memo tay, dọn subscription/observer trong `useEffect` cleanup, Web Worker cho tính toán nặng.
- Thuật toán: đổi cấu trúc dữ liệu (map/set, heap, trie) trước khi vi tối ưu; xem `patterns-algorithms-selection`.

## 6. Quan sát hiệu năng
Metric RED (rate/errors/duration) mỗi endpoint; trace phân rã thời gian (DB, upstream, serialize); slow-query log; Web Vitals thực địa (RUM) gắn `remote.name`. Kiểm hồi quy bằng benchmark/load test (k6) trong CI cho đường găng.

## 7. Checklist
- [ ] Đã `EXPLAIN` truy vấn mới; không Seq Scan ngoài ý muốn; index khớp truy vấn
- [ ] Không N+1 (có test đếm query); không `SELECT *`; danh sách dùng keyset
- [ ] Ghi theo lô; transaction ngắn, không I/O mạng bên trong
- [ ] Màn hình dựng bằng ≤ 2–3 request song song; có batch endpoint cho thao tác lặp
- [ ] Có chiến lược cache + invalidation + chống stampede
- [ ] Không nạp cả tập lớn vào bộ nhớ; có backpressure
- [ ] Bundle/latency trong ngân sách; có đo trước/sau

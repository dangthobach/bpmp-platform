# PostgreSQL — mẫu & bảng quyết định

## Mục lục
1. Quy trình đọc EXPLAIN
2. Chọn loại index
3. Keyset pagination
4. Ghi theo lô
5. Hàng đợi bằng SKIP LOCKED
6. JPA/Hibernate checklist
7. Read model cho màn hình tổng hợp
8. Cấu hình an toàn

> Một số tính năng phụ thuộc phiên bản PostgreSQL (ví dụ `uuidv7()` từ 18); kiểm tra phiên bản đang chạy.

## 1. Đọc EXPLAIN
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

## 2. Chọn index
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

## 3. Keyset pagination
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

## 4. Ghi theo lô
```sql
-- nhiều dòng một câu lệnh
INSERT INTO items (id, case_id, name) SELECT * FROM unnest($1::uuid[], $2::uuid[], $3::text[]);
-- upsert
INSERT INTO items (...) VALUES ... ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name;
-- khối lớn
COPY items (id, case_id, name) FROM STDIN (FORMAT binary);
```
Kích thước lô 500–5.000 dòng tuỳ độ rộng dòng; mỗi lô một transaction để lỗi không huỷ toàn bộ; ghi nhận lô thất bại để thử lại. Với dữ liệu nhập lớn từ file, validate trước ở bảng staging rồi merge.

## 5. Hàng đợi bằng SKIP LOCKED
```sql
WITH picked AS (
  SELECT id FROM jobs WHERE state='QUEUED' ORDER BY priority DESC, created_at
  FOR UPDATE SKIP LOCKED LIMIT 20)
UPDATE jobs j SET state='RUNNING', locked_at=now(), worker=$1
FROM picked WHERE j.id = picked.id RETURNING j.*;
```
Thêm `lease`/`heartbeat` để thu hồi job của worker chết (`locked_at < now() - interval '5 min'`).

## 6. JPA/Hibernate checklist
- `spring.jpa.open-in-view=false`; truy vấn đọc dùng DTO projection (interface/record) hoặc `@Query` constructor expression.
- N+1: `@EntityGraph`/`JOIN FETCH` có chọn lọc; **không** fetch nhiều collection cùng lúc (Cartesian) → tách truy vấn + `@BatchSize` hoặc `hibernate.default_batch_fetch_size`.
- Mọi association `@ManyToOne`/`@OneToOne` đặt `LAZY`.
- Batch: `hibernate.jdbc.batch_size=50`, `order_inserts/order_updates=true`; ID dùng sequence (IDENTITY làm tắt batch insert) hoặc UUID sinh ở app.
- Bulk update/delete bằng `@Modifying` JPQL/SQL; `StatelessSession`/JDBC cho lô lớn; `flush()/clear()` định kỳ để không phình persistence context.
- `@Transactional(readOnly = true)` cho truy vấn đọc.

## 7. Read model cho màn hình tổng hợp
Màn hình "tổng quan hồ sơ" cần dữ liệu từ 4 service → service `projection` nghe event của 4 service, cập nhật bảng phẳng `case_overview` (denormalized, index theo truy vấn UI) → BFF đọc **một** truy vấn. Đánh đổi: nhất quán cuối cùng (độ trễ vài trăm ms–giây) — hiển thị `updatedAt` và cho phép làm mới.

## 8. Cấu hình an toàn
```
statement_timeout = '5s'            -- OLTP; đặt riêng cho job/báo cáo
lock_timeout = '2s'
idle_in_transaction_session_timeout = '30s'
```
Đặt theo role/service; job dài dùng role riêng với timeout lớn hơn.

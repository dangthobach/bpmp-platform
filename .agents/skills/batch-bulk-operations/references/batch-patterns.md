# Mẫu triển khai batch

## Mục lục
1. Schema job & mục
2. Vòng lặp worker (giả mã)
3. Chunk size & song song
4. Streaming import với staging
5. Retry dòng lỗi
6. Huỷ & timeout
7. Kiểm thử

## 1. Schema (PostgreSQL)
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

## 2. Vòng lặp worker (giả mã)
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

## 3. Chunk size & song song
- Chunk: 100–1.000 mục (mục nặng → nhỏ hơn). Cân bằng: chunk nhỏ → commit nhiều, cập nhật tiến trình mượt; chunk lớn → ít overhead nhưng mất nhiều khi lỗi.
- Song song C: bắt đầu bằng min(số core, giới hạn upstream) rồi đo; nếu mục I/O-bound, C có thể cao hơn (virtual threads/goroutine) nhưng bị chặn bởi bulkhead/rate limit của upstream.
- Giới hạn toàn hệ thống: số job RUNNING đồng thời mỗi loại/tenant; hàng đợi công bằng giữa tenant (round-robin) để job lớn không bỏ đói job nhỏ.

## 4. Streaming import với staging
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

## 5. Retry dòng lỗi
`POST /jobs/{id}:retryFailed` tạo **job con** (tham chiếu `parent_job_id`) chỉ chứa mục `ERROR` có lỗi retry-được (`transient`) hoặc mục người dùng đã sửa dữ liệu nguồn; không chạy lại mục `OK`. Idempotent theo `(job_id, item_key)`.

## 6. Huỷ & timeout
Huỷ = đặt `cancel_requested`; worker kiểm tra giữa các chunk (huỷ "mềm"), không bỏ dở giữa chunk. Mục đã `OK` giữ nguyên (không rollback) trừ khi nghiệp vụ có hành động bù được khai báo. Job quá hạn (`expires_at`) tự `FAILED(TIMEOUT)`; kết quả dọn theo TTL.

## 7. Kiểm thử
- Kill worker giữa chunk → job tiếp tục, không trùng, không mất.
- Gửi cùng `Idempotency-Key` hai lần → một job.
- 1 triệu dòng giả lập → bộ nhớ phẳng (kiểm heap), thông lượng đạt ngân sách.
- Mục lỗi ngẫu nhiên 5% → `PARTIAL`, báo cáo lỗi đúng dòng/cột, retryFailed chỉ chạy dòng lỗi.
- Upstream chậm/429 → worker giảm tốc (backpressure), không sập upstream.

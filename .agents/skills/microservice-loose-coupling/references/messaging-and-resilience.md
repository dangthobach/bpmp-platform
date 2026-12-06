# Messaging & Resilience — chi tiết cài đặt

## Mục lục
1. Schema outbox/inbox (PostgreSQL)
2. Relay outbox
3. Consumer idempotent
4. Saga orchestration tối giản
5. Retry/backoff/jitter
6. Versioning event
7. Kiểm thử

## 1. Schema (PostgreSQL)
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

## 2. Relay outbox
- Poller: `SELECT ... WHERE published_at IS NULL ORDER BY created_at LIMIT :n FOR UPDATE SKIP LOCKED` → publish batch → `UPDATE ... SET published_at = now()` cùng transaction. `SKIP LOCKED` cho phép nhiều relay chạy song song không giẫm nhau.
- Thứ tự theo aggregate: gửi cùng `key = aggregate_id`; producer bật idempotence (`enable.idempotence=true`, `acks=all`).
- CDC (Debezium outbox event router) là lựa chọn khi độ trễ thấp/lượng lớn; vẫn giữ nguyên bảng outbox.

## 3. Consumer idempotent (khung chung)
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

## 4. Saga orchestration tối giản
Trạng thái saga lưu bảng `saga_instance(id, type, state, step, data jsonb, version)`; mỗi bước là command + chờ event trả lời; mỗi bước có **hành động bù** (compensation) idempotent. Quy tắc: bước có thể thất bại nằm *trước* bước không thể hoàn tác; có timeout cho từng bước; trạng thái cuối luôn là `COMPLETED` hoặc `COMPENSATED` (hoặc `NEEDS_MANUAL` kèm hàng đợi cho con người). Với BPMP, quy trình dài hạn nên là workflow trong engine, không tự viết saga lặp lại engine.

## 5. Retry/backoff/jitter
`sleep = random(0, min(cap, base * 2^attempt))` (full jitter), `base=100ms`, `cap=5s`, tối đa 3 lần, dừng khi hết deadline của caller. Chỉ retry khi: mạng/timeout, `429`, `502/503/504`. Không retry `4xx` khác. Lời gọi không idempotent chỉ retry nếu có Idempotency-Key.

## 6. Versioning event
- Thêm field tuỳ chọn: giữ nguyên `v1`.
- Đổi nghĩa/xoá: `type` mới `...v2`; producer phát **cả hai** trong giai đoạn chuyển đổi, đo lag consumer `v1` về 0 rồi tắt.
- Schema registry (Avro/Protobuf/JSON Schema) với chế độ tương thích `BACKWARD_TRANSITIVE` cho consumer-first rollout.

## 7. Kiểm thử
- Unit: domain thuần.
- Integration: Testcontainers (PostgreSQL + Kafka/Redpanda); kiểm tra gửi trùng event 2 lần → trạng thái không đổi.
- Chaos nhẹ: ngắt upstream, tăng độ trễ (Toxiproxy) → xác nhận timeout/breaker/fallback hoạt động và UI nhận lỗi có cấu trúc.
- Contract: Pact/schema-diff chạy trong CI cả hai phía.

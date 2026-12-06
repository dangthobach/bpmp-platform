
# Batch & Bulk Operations

> **Phạm vi áp dụng:** Thiết kế và triển khai xử lý batch/bulk end-to-end cho BPMP — API thao tác hàng loạt (batchGet, bulk update), job bất đồng bộ 202 Accepted với tiến trình SSE, partial success theo từng dòng, import/export file lớn (CSV/Excel) có staging + validate, idempotency, chunking, backpressure, retry dòng lỗi, huỷ job, và UI chọn nhiều/bulk action/báo cáo lỗi. Áp dụng khi người dùng nói batch, bulk, hàng loạt, import/export, upload Excel/CSV, xử lý file lớn, job nền, tiến trình, xử lý nhiều hồ sơ cùng lúc, "chạy lại các dòng lỗi" — kể cả khi họ chỉ nói "cho phép chọn nhiều và duyệt".

Batch tốt có ba tính chất: **nhanh** (xử lý theo lô, song song có kiểm soát), **bền** (chạy lại không hỏng, tiếp tục được sau sự cố), **minh bạch** (người dùng biết từng mục thành công/thất bại và vì sao).

## 1. Chọn mô hình theo kích thước
| Quy mô | Mô hình | Phản hồi |
|---|---|---|
| ≤ ~200 mục, xử lý < ~2 s | Bulk đồng bộ (`:batchUpdate`) | `200` + kết quả từng mục |
| 200 – vài chục nghìn mục, hoặc > 2 s | Job bất đồng bộ | `202 Accepted` + `Location: /jobs/{id}` |
| File lớn / hàng triệu dòng | Upload (presigned URL) → staging → job streaming | `202` + tiến trình |
Ngưỡng điều chỉnh theo SLO; nguyên tắc: **không giữ kết nối HTTP cho việc dài**.

## 2. Hợp đồng API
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

## 3. Cấu trúc xử lý phía service
1. **Nhận & ghi nhận**: lưu `job` + danh sách mục (hoặc tham chiếu file) trong một transaction; trả `202` ngay.
2. **Worker** lấy job bằng `FOR UPDATE SKIP LOCKED` + lease/heartbeat (thu hồi khi worker chết).
3. **Chia chunk** (vd 100–1.000 mục/chunk): mỗi chunk một transaction → lỗi một chunk không huỷ cả job; ghi checkpoint (`last_processed_index`) để tiếp tục sau sự cố.
4. **Song song có giới hạn**: worker pool cố định (hoặc semaphore); tôn trọng giới hạn của upstream (rate limit, bulkhead); backpressure bằng hàng đợi có kích thước giới hạn.
5. **Idempotent theo mục**: kết quả mỗi mục lưu theo `(job_id, item_key)`; xử lý lại bỏ qua mục đã `ok`.
6. **Lỗi theo mục**: phân loại (validation/domain/transient); transient retry có backoff, còn lại ghi lỗi kèm `code` + `pointer` (dòng/cột) rồi đi tiếp.
7. **Hoàn tất**: tổng hợp `summary`, phát event `job.completed.v1` (qua outbox), thông báo cho người dùng; giữ kết quả theo TTL.
Mẫu bảng, thuật toán chunk, streaming file: `references/batch-patterns.md`.

## 4. Import file lớn (CSV/Excel)
- Upload trực tiếp lên object storage bằng presigned URL (không đi qua service); service chỉ nhận tham chiếu.
- **Streaming parse** (không nạp cả file vào RAM): CSV theo dòng; Excel dùng SAX/streaming reader.
- **Staging**: nạp vào bảng staging bằng `COPY`, validate bằng SQL tập hợp (kiểu, bắt buộc, trùng, khoá ngoại), đánh dấu lỗi từng dòng → người dùng xem trước (dry-run) → xác nhận → merge vào bảng thật trong chunk.
- Báo cáo lỗi tải về được (CSV: số dòng, cột, mã lỗi, thông điệp, giá trị gốc) để sửa và nạp lại **chỉ các dòng lỗi**.
- Nếu môi trường có engine validate/migrate riêng (ví dụ runtime Rust cho Excel/CSV), service Java/Go chỉ điều phối job và nhận kết quả — không tự viết lại logic parse nặng.

## 5. Export file lớn
Job bất đồng bộ → ghi stream ra object storage (CSV/XLSX streaming, nén) → trả link tải có hạn (`resultUrl`, presigned, TTL ngắn) → thông báo khi xong. Đọc dữ liệu bằng cursor/keyset, không `OFFSET`, không nạp cả tập.

## 6. UI cho batch
- Chọn nhiều: "chọn trang này" khác "chọn tất cả N kết quả" (gửi *bộ lọc* + danh sách loại trừ thay vì N id khi N lớn; server giải ra tập mục tại thời điểm chạy và chốt snapshot).
- Xác nhận trước khi chạy: nêu số lượng + tác động; hành động nguy hiểm cần xác nhận rõ.
- Tiến trình: thanh tiến độ + đếm ok/lỗi theo thời gian thực (SSE), cho **rời trang** (job tiếp tục), thông báo khi xong, nút Huỷ.
- Kết quả: bảng lỗi theo dòng (lọc "chỉ lỗi"), tải báo cáo, nút "Thử lại các dòng lỗi".
- Không khoá giao diện trong lúc chạy; không mất kết quả khi tải lại trang (đọc lại từ `jobId` trong URL).
Chi tiết giao diện: `clean-responsive-ui/references/ui-patterns.md` (mục 5).

## 7. Những lỗi thiết kế hay gặp
Giữ HTTP request nhiều phút; một transaction cho cả triệu dòng; nạp cả file vào RAM; "tất cả hoặc không gì" khi người dùng cần biết dòng nào hỏng; không idempotent nên bấm lại sinh trùng; N id dài trong URL/body khi chọn tất cả; worker không lease nên job treo mãi; không giới hạn đồng thời làm sập upstream; không TTL cho kết quả job.

## 8. Checklist
- [ ] Ngưỡng chọn đồng bộ/bất đồng bộ rõ ràng; `202` + job + SSE
- [ ] Partial success theo mục; có `retryFailed`
- [ ] Idempotency-Key + idempotent theo mục; checkpoint theo chunk
- [ ] Streaming (không phình RAM); backpressure; giới hạn đồng thời
- [ ] Staging + dry-run cho import; báo cáo lỗi tải được
- [ ] Quyền kiểm từng mục; audit log cho thao tác hàng loạt
- [ ] UI: tiến trình, huỷ, rời trang được, kết quả từng dòng

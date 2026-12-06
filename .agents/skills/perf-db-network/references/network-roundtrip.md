# Giảm round-trip mạng — mẫu endpoint & BFF

## Mục lục
1. Chẩn đoán waterfall
2. BFF / endpoint theo màn hình
3. Batch endpoint chuẩn
4. Cache HTTP (ETag, SWR)
5. Song song hoá & prefetch phía client
6. Giao thức & hạ tầng
7. Thời gian thực

## 1. Chẩn đoán waterfall
Mở tab Network/Performance, tìm chuỗi request nối đuôi (B chỉ bắt đầu sau A) và số request/trang. Nguyên nhân thường gặp: component con tự fetch sau khi cha render, phụ thuộc dữ liệu giữa các call, nạp code remote rồi mới fetch dữ liệu. Giải pháp: nâng việc fetch lên route loader (chạy song song với nạp code), gộp bằng BFF, hoặc prefetch.

## 2. BFF / endpoint theo màn hình
```
GET /ui/cases/{id}/overview
→ { case, assignee, openTasks[ ≤20 ], recentDocuments[ ≤10 ], permissions, updatedAt }
```
- BFF gọi nội bộ **song song** (deadline chung, mỗi upstream có timeout riêng), gộp kết quả, **trả phần thành công + đánh dấu phần thiếu** (`sections.documents = { status: "unavailable", retryable: true }`) thay vì lỗi toàn trang.
- BFF thuộc về team UI (một BFF/ứng dụng hoặc remote), chỉ chứa gộp/biến đổi, **không chứa nghiệp vụ**; nghiệp vụ ở service.
- Ưu tiên đọc từ projection thay vì fan-out nhiều service nếu màn hình nóng.

## 3. Batch endpoint chuẩn
```
POST /v1/cases:batchGet        { "ids": ["...","..."] }            (≤ 200 ids)
→ 200 { "results": [ {"id":"..","status":"ok","data":{..}}, {"id":"..","status":"error","error":{"code":"NOT_FOUND"}} ] }
```
- Luôn trả kết quả **từng phần tử** (một phần tử lỗi không làm hỏng cả lô); giữ thứ tự hoặc kèm `id` tương quan.
- Giới hạn số phần tử + kích thước payload; vượt → `413/422` rõ ràng.
- Thao tác ghi hàng loạt dài → `202` + job (xem `batch-bulk-operations`).
- Phía client: gom yêu cầu trong cùng "tick" (DataLoader pattern) thành một batch.

## 4. Cache HTTP
- Tài nguyên GET đọc nhiều: `ETag` (hash phiên bản/`updatedAt`) + `Cache-Control: private, max-age=0, must-revalidate` → 304 tiết kiệm payload; hoặc `max-age=N, stale-while-revalidate=M` cho dữ liệu chịu trễ.
- Asset băm tên: `public, max-age=31536000, immutable`. `mf-manifest.json`/`index.html`: `no-cache`.
- `Vary` đúng (`Accept-Encoding`, `Authorization` nếu cần); không để CDN cache phản hồi riêng tư.
- Ghi (PUT/PATCH) hỗ trợ `If-Match` để chống ghi đè (optimistic concurrency) + trả `ETag` mới.

## 5. Song song hoá & prefetch (client)
```ts
// route loader: dữ liệu và code remote cùng lúc
export const loader = ({ params }) => Promise.all([
  queryClient.ensureQueryData(overviewQuery(params.id)),
  preloadRemote('mfeCases/routes'),
]);
```
Prefetch khi hover/focus liên kết; `staleTime` đủ dài để điều hướng quay lại không gọi lại; huỷ request khi rời màn hình (`AbortSignal`) để không lãng phí.

## 6. Giao thức & hạ tầng
- HTTP/2 (multiplex) bật mặc định ở ingress; HTTP/3 nếu CDN/ingress hỗ trợ cho mạng di động.
- Nén `br` cho text tĩnh, `gzip/zstd` động; payload JSON gọn (tên field ngắn gọn hợp lý, bỏ field null thừa).
- Service-service nội bộ: gRPC (binary, streaming, deadline) hoặc HTTP/2 keep-alive pooling; đặt `MaxIdleConnsPerHost`/pool đủ lớn.
- Giảm hop: gateway không làm thêm vòng gọi; đặt service thường nói chuyện với nhau cùng AZ/node pool.

## 7. Thời gian thực
SSE cho luồng một chiều (tiến trình job, thông báo) — đơn giản, qua HTTP/2, tự kết nối lại; WebSocket khi cần hai chiều. Tránh polling < 5 s; nếu buộc polling: backoff theo trạng thái + `ETag`/`If-None-Match`, dừng khi tab ẩn (`visibilitychange`).

# Danh mục pattern phân tán — khi nào dùng, đánh đổi

## Mục lục
1. Outbox + Inbox
2. Saga
3. CQRS nhẹ / Projection
4. BFF / API Composition
5. Circuit Breaker, Bulkhead
6. Strangler Fig
7. Claim Check
8. Event Sourcing (cân nhắc kỹ)
9. Bảng chọn nhanh

## 1. Outbox + Inbox
- Dùng khi: ghi DB và phát event phải nhất quán. Đánh đổi: thêm bảng/relay, độ trễ nhỏ; đổi lại không mất/không phát đôi event.
- Chi tiết: `microservice-loose-coupling/references/messaging-and-resilience.md`.

## 2. Saga
- Choreography: mỗi service nghe event rồi phản ứng. Đơn giản với ≤ 3 bước, khó theo dõi khi nhiều nhánh.
- Orchestration: một điều phối viên giữ trạng thái; dễ quan sát/bù trừ, thêm một thành phần. Với quy trình dài hạn có người tham gia, dùng engine workflow của BPMP thay vì tự viết.
- Luôn có hành động bù idempotent, timeout từng bước, trạng thái cuối rõ ràng.

## 3. CQRS nhẹ / Projection
- Tách model ghi (chuẩn hoá, bất biến nghiệp vụ) và model đọc (phẳng, theo màn hình), đồng bộ bằng event.
- Đánh đổi: nhất quán cuối cùng, thêm pipeline; đổi lại truy vấn nhanh, không join xuyên service.
- Bắt đầu bằng một projection cho màn hình nóng nhất, không áp dụng toàn hệ thống.

## 4. BFF / API Composition
- Một lớp mỏng cho mỗi ứng dụng UI, gộp/biến đổi dữ liệu, gọi song song, trả phần thiếu có đánh dấu.
- Không chứa nghiệp vụ; không thành "gateway thần thánh". Thuộc team UI để thay đổi theo màn hình nhanh.

## 5. Circuit Breaker, Bulkhead
- Breaker: đóng → mở khi tỉ lệ lỗi/chậm vượt ngưỡng trong cửa sổ → nửa mở thử vài request. Khi mở trả fallback trung thực.
- Bulkhead: cô lập tài nguyên (pool/semaphore) theo upstream.
- Đo: số lần mở breaker, tỉ lệ fallback, độ sâu hàng đợi bulkhead.

## 6. Strangler Fig
- Đặt lớp định tuyến (gateway/shell) trước hệ thống cũ; chuyển từng route/chức năng sang service/remote mới; so sánh kết quả (shadow/dual-run) trước khi chuyển; tắt phần cũ khi lưu lượng về 0.
- Áp dụng cho cả backend (route theo path/tenant) và frontend (shell nạp remote mới thay màn hình cũ).

## 7. Claim Check
- Lưu payload lớn ở object storage, gửi tham chiếu + checksum qua hàng đợi/event. Giữ message nhỏ, tránh vượt giới hạn broker, giảm băng thông.

## 8. Event Sourcing (cân nhắc kỹ)
- Chỉ khi cần tái dựng lịch sử/audit chặt chẽ hoặc phân tích theo thời gian là lõi nghiệp vụ. Chi phí: versioning event, snapshot, truy vấn phức tạp. Phần lớn nhu cầu audit đáp ứng được bằng bảng audit + outbox.

## 9. Bảng chọn nhanh
| Câu hỏi | Trả lời → Pattern |
|---|---|
| Cần nhất quán nhiều service? | Có → Saga/engine; Không → Event + eventual consistency |
| Màn hình cần > 2 nguồn? | Projection (nóng) hoặc BFF (nguội) |
| Upstream hay chậm? | Timeout + Breaker + Bulkhead + fallback `stale` |
| Thay hệ thống cũ? | Strangler + shadow run |
| Message lớn? | Claim Check |
| Cần phát event sau ghi? | Outbox |

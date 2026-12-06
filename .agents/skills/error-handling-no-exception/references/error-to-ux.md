# Ánh xạ lỗi → trải nghiệm người dùng

## Mục lục
1. Bảng ánh xạ
2. Mẫu thông điệp
3. Vị trí hiển thị
4. Tự thử lại & khôi phục
5. Các lỗi UX hay gặp

## 1. Bảng ánh xạ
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

## 2. Mẫu thông điệp (công thức: chuyện gì + vì sao + làm gì)
- Tệ: "Có lỗi xảy ra." / "Error 500" / "Invalid request".
- Tốt: "Không thể lưu hồ sơ vì hạn xử lý đã qua. Chọn ngày trong tương lai rồi lưu lại."
- Giọng văn: trung tính, không đổ lỗi người dùng, không thuật ngữ kỹ thuật; mã tham chiếu đặt phụ, có nút sao chép.

## 3. Vị trí hiển thị
Lỗi xuất hiện **gần nơi gây ra** (field → inline; thao tác trên dòng → ngay dòng; tải trang → vùng nội dung). Toast chỉ cho thông tin tạm thời và không quan trọng; lỗi cần hành động thì không dùng toast tự biến mất. Không chặn cả màn hình nếu chỉ một phần hỏng.

## 4. Tự thử lại & khôi phục
- Tự thử lại 1–2 lần (backoff) với lỗi transient của thao tác an toàn; sau đó mới hiện lỗi + nút thủ công.
- Giữ nguyên dữ liệu đã nhập; lưu nháp cục bộ (in-memory hoặc `sessionStorage` nếu được phép) trước khi gửi.
- Mutation lạc quan: rollback + giải thích khi server từ chối (đừng để dữ liệu "nhảy" im lặng).
- Dữ liệu cũ vẫn hiển thị khi refetch lỗi, kèm nhãn "Dữ liệu chưa được cập nhật" và nút làm mới.

## 5. Lỗi UX hay gặp
Spinner vô hạn (thiếu timeout/biên lỗi); lỗi chỉ ở console; xoá form khi lỗi; một lỗi nhỏ làm trắng cả trang; toast lỗi biến mất trước khi đọc xong; cùng một lỗi hiện nhiều lần (log/toast trùng ở mỗi tầng); thông điệp khác nhau cho cùng `code` ở các màn hình (dùng một `ErrorState` chung).

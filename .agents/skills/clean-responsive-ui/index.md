
# Clean & Responsive UI

> **Phạm vi áp dụng:** Xây dựng giao diện clean, responsive, dễ dùng cho cockpit nghiệp vụ BPMP — layout mobile-first (container query, grid, fluid type), design token, đủ bốn trạng thái loading/empty/error/success, bảng dữ liệu lớn (virtualization, sticky, bulk select), form chống lỗi, tối ưu cảm nhận tốc độ (skeleton, optimistic UI), accessibility cơ bản. Áp dụng khi người dùng nhờ làm/sửa/review UI, màn hình danh sách, form, dashboard, bảng, responsive, mobile, "giao diện đẹp", "UI sạch", "UX", hoặc hiển thị lỗi/tiến trình cho người dùng — kể cả khi họ chỉ mô tả chức năng mà chưa nói gì về giao diện.

UI "clean" ở đây = **ít thứ trên màn hình, nhưng đúng thứ, ở đúng trạng thái**. Với ứng dụng nghiệp vụ, sạch nghĩa là người dùng luôn biết: mình đang ở đâu, hệ thống đang làm gì, việc gì đã xong, lỗi là gì và làm gì tiếp.

## 1. Quy trình thiết kế một màn hình
1. Nêu **một tác vụ chính** của màn hình (ví dụ "duyệt hàng loạt hồ sơ"). Mọi thứ không phục vụ nó thì hạ cấp (menu phụ, drawer, tab).
2. Liệt kê **dữ liệu + trạng thái**: đang tải, rỗng, lỗi toàn trang, lỗi từng phần, đang lưu, đã lưu, không có quyền, offline.
3. Chọn mẫu layout (mục 2), dùng component từ `packages/ui` (xem `microfrontend-react-platform`); chỉ viết component mới khi chưa có.
4. Viết UI **mobile-first**, mở rộng dần bằng breakpoint/container query.
5. Kiểm theo checklist cuối tài liệu.

## 2. Layout & responsive
- **Mobile-first**, breakpoint theo nội dung (không theo thiết bị): ~`40rem`, `64rem`, `80rem`.
- Dùng **CSS Grid/Flex + `gap`**, đơn vị `rem`/`ch`/`%`; `clamp()` cho cỡ chữ và khoảng cách (fluid); `min-height: 100dvh` thay `100vh`.
- **Container queries** (`@container`) cho component tái sử dụng — component thích ứng theo chỗ nó được đặt (trong remote hẹp hay shell rộng), không theo viewport.
- Bảng trên mobile: chuyển thành **danh sách thẻ** (mỗi dòng một card, field quan trọng nhất ở trên) hoặc cuộn ngang có cột ghim; không thu nhỏ chữ để nhét vừa.
- Điều hướng: sidebar thu gọn ≥ 64rem; bottom bar/drawer dưới ngưỡng. Vùng chạm ≥ 44×44 px; khoảng cách giữa target ≥ 8 px.
- Không khoá hướng, không `overflow-x` ở body; hỗ trợ zoom 200% và chữ lớn.

## 3. Design token (một nguồn sự thật)
Màu ngữ nghĩa (`--color-bg`, `--color-surface`, `--color-text`, `--color-danger`…), thang spacing (4/8 px), radius, bóng, typography, motion — định nghĩa trong `packages/tokens` dạng CSS variables, có chế độ sáng/tối (`prefers-color-scheme` + `data-theme`). Không dùng mã màu thô trong component. Tương phản chữ ≥ 4.5:1 (3:1 cho chữ lớn/biểu tượng). Trạng thái không chỉ dựa vào màu (kèm icon/nhãn).

## 4. Bốn trạng thái bắt buộc (và trạng thái lỗi phải *có ích*)
| Trạng thái | Cách làm |
|---|---|
| Loading | Skeleton đúng hình dạng nội dung (tránh nhảy layout); chỉ spinner cho hành động ngắn; giữ dữ liệu cũ khi refetch (`keepPreviousData`) |
| Empty | Giải thích vì sao rỗng + hành động tiếp theo (nút tạo mới / xoá bộ lọc) |
| Error | Thông điệp bằng ngôn ngữ người dùng + **nguyên nhân gần đúng** + **việc có thể làm** (Thử lại / Liên hệ / Sửa trường X) + mã tham chiếu (`traceId`) để hỗ trợ tra cứu; lỗi cục bộ không che cả trang |
| Success | Xác nhận ngắn (toast/inline), không chặn thao tác; có "Hoàn tác" cho hành động đảo ngược được |
Ánh xạ lỗi kỹ thuật → thông điệp UX: `error-handling-no-exception/references/error-to-ux.md`. **Không bao giờ** để màn hình trắng, spinner vô hạn, hay lỗi chỉ ở console.

## 5. Bảng dữ liệu lớn & thao tác hàng loạt
- Virtualization (TanStack Virtual) khi > ~100 dòng; phân trang keyset hoặc infinite scroll có giữ vị trí; header sticky; cột ghim; độ rộng cột lưu theo người dùng.
- Chọn nhiều dòng: checkbox + "chọn tất cả trang này" / "chọn tất cả N kết quả" (tách bạch); thanh bulk action xuất hiện khi có chọn.
- Lọc/sắp xếp/phân trang **ở server** và phản ánh trong URL (chia sẻ, back/forward đúng).
- Thao tác hàng loạt: hiển thị tiến trình + kết quả từng dòng (xem `batch-bulk-operations`).
- Ô sửa nhanh tại chỗ: lưu optimistic + hiển thị lỗi ngay tại ô khi server từ chối.

## 6. Form chống lỗi
- Validate bằng schema dùng chung với kiểu; thông báo cạnh field, ngôn ngữ cụ thể ("Số điện thoại cần 10 chữ số"), không chỉ tô đỏ.
- Validate khi `blur` + khi submit; không báo lỗi trong lúc người dùng đang gõ lần đầu.
- Nút gửi: vô hiệu hoá khi đang gửi (chống double-submit) + gửi kèm `Idempotency-Key`; giữ nguyên dữ liệu đã nhập khi lỗi.
- Form dài → chia bước có lưu nháp tự động; cảnh báo khi rời trang có thay đổi chưa lưu.
- `autocomplete`, `inputmode`, `type` đúng cho bàn phím mobile.

## 7. Cảm nhận tốc độ
Skeleton thay vì spinner; optimistic update cho thao tác chắc chắn thành công; prefetch khi hover/focus; ảnh `loading="lazy"` + kích thước cố định; `content-visibility: auto` cho danh sách dài; tránh animation khiến layout shift; tôn trọng `prefers-reduced-motion`.

## 8. Accessibility cơ bản (không thương lượng)
HTML ngữ nghĩa (`button` ≠ `div`), nhãn cho mọi control, thứ tự focus hợp lý + focus ring nhìn thấy, đóng dialog bằng `Esc` và trả focus, thông báo thay đổi động bằng `aria-live`, bảng có `scope`/caption, ảnh có `alt`. Dùng headless primitive (Radix/React Aria) thay vì tự dựng widget phức tạp.

## 9. Checklist trước khi giao
- [ ] Dùng được ở 360 px, 768 px, 1280 px; không cuộn ngang ngoài ý muốn
- [ ] Đủ loading / empty / error / success / không quyền
- [ ] Bàn phím đi hết luồng chính; tương phản đạt; có nhãn cho control
- [ ] Không layout shift khi dữ liệu về; CLS ≈ 0
- [ ] Lỗi hiển thị cụ thể, có hành động tiếp theo và `traceId`
- [ ] Chỉ dùng token/component chung; không CSS toàn cục, không mã màu thô
- [ ] Danh sách dài có virtualization/phân trang; bulk action có tiến trình

Mẫu cụ thể (CSS, component trạng thái, bảng responsive): `references/ui-patterns.md`.

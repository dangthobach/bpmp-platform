# Mẫu UI cụ thể

## Mục lục
1. Token & CSS nền
2. Container query cho component
3. Trạng thái dữ liệu (`AsyncBoundary`)
4. Bảng responsive → thẻ
5. Thanh tiến trình thao tác hàng loạt
6. Form với Actions + schema

## 1. Token & CSS nền
```css
/* packages/tokens/tokens.css */
:root {
  color-scheme: light dark;
  --space-1: .25rem; --space-2: .5rem; --space-3: .75rem; --space-4: 1rem; --space-6: 1.5rem;
  --radius: .5rem;
  --font-body: system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
  --text-sm: clamp(.875rem, .85rem + .1vw, .9375rem);
  --text-md: clamp(1rem, .95rem + .2vw, 1.125rem);
  --color-bg: #fff; --color-surface: #f6f7f9; --color-text: #111827;
  --color-muted: #4b5563; --color-border: #d9dde3;
  --color-primary: #0b5fff; --color-danger: #b42318; --color-success: #067647;
}
@media (prefers-color-scheme: dark) {
  :root:not([data-theme="light"]) {
    --color-bg: #0f1115; --color-surface: #171a21; --color-text: #e8eaee;
    --color-muted: #a3a9b5; --color-border: #2a2f3a; --color-primary: #6b9bff;
  }
}
:root[data-theme="dark"] { /* giống khối dark ở trên */ }
@media (prefers-reduced-motion: reduce) { * { animation: none !important; transition: none !important; } }
```
(Kiểm lại tỉ lệ tương phản thực tế bằng công cụ trước khi chốt bảng màu.)

## 2. Container query
```css
.case-card-host { container-type: inline-size; }
.case-card { display: grid; gap: var(--space-3); }
@container (min-width: 36rem) { .case-card { grid-template-columns: 1fr auto; } }
```
Component co giãn theo vùng chứa, dùng được ở remote hẹp lẫn trang rộng.

## 3. `AsyncBoundary` — một chỗ xử lý bốn trạng thái
```tsx
type Props<T> = { query: UseQueryResult<T, ApiError>; empty?: (d: T) => boolean;
  skeleton: ReactNode; emptyState: ReactNode; children: (d: T) => ReactNode };
export function AsyncBoundary<T>({ query, empty, skeleton, emptyState, children }: Props<T>) {
  if (query.isPending) return <>{skeleton}</>;
  if (query.isError)   return <ErrorState error={query.error} onRetry={() => query.refetch()} />;
  if (empty?.(query.data)) return <>{emptyState}</>;
  return <>{children(query.data)}{query.isFetching && <TopProgressBar />}</>;
}
```
`ErrorState` nhận `ApiError` có cấu trúc (`code`, `title`, `detail`, `traceId`, `retryable`) → chọn thông điệp + nút phù hợp. Một component, mọi màn hình nhất quán.

## 4. Bảng responsive → thẻ
- ≥ 64rem: `<table>` ảo hoá, header sticky.
- < 64rem: render cùng dữ liệu bằng `renderCard(row)`; cột "chính" làm tiêu đề thẻ, tối đa 3–4 field phụ, phần còn lại trong "Xem thêm".
- Chọn component theo container width (`ResizeObserver`/container query), không theo `window.innerWidth`.

## 5. Tiến trình thao tác hàng loạt
Hiển thị: `Đang xử lý 340/1.200 (28%)` + thanh tiến trình + nút Huỷ + khi xong: `1.150 thành công · 50 thất bại [Tải báo cáo lỗi] [Thử lại các dòng lỗi]`. Dữ liệu tiến trình lấy từ SSE/polling của job (xem `batch-bulk-operations`). Người dùng có thể rời trang; job tiếp tục và thông báo khi xong.

## 6. Form với schema
```tsx
const Schema = z.object({ title: z.string().min(3, 'Tiêu đề cần ít nhất 3 ký tự'),
                          dueDate: z.coerce.date().min(new Date(), 'Hạn phải ở tương lai') });
// React Hook Form + zodResolver; submit gửi Idempotency-Key; lỗi server (errors[]) map ngược vào field theo `pointer`.
```
Lỗi server dạng `errors: [{ pointer: '/dueDate', detail: '...' }]` được map về đúng field — người dùng không bao giờ thấy "Có lỗi xảy ra" chung chung khi server biết rõ field nào sai.

# Chiến lược tái sử dụng component

## Mục lục
1. Phân tầng & quy tắc sở hữu
2. Thiết kế API component bền vững
3. Mẫu code: compound + slots
4. Dữ liệu vào component
5. Phiên bản & phát hành
6. Kiểm chứng

## 1. Phân tầng & sở hữu
| Tầng | Chứa | Được biết | Không được biết |
|---|---|---|---|
| tokens | biến thiết kế | — | React, nghiệp vụ |
| headless | hành vi, a11y | tokens (tuỳ chọn) | style cứng, nghiệp vụ |
| ui | component có style | tokens, headless | API, domain |
| widgets | UI + dữ liệu nhỏ | ui, api-client | remote khác |
| features | trang nghiệp vụ | tất cả ở trên | feature khác (qua contract) |
Chỉ chuyển một thứ lên tầng trên khi đã có ≥ 2 nơi dùng và hình dạng ổn định ("rule of three" nhẹ).

## 2. API component bền vững
- Props ít, có ý nghĩa; thay `isPrimary/isLarge/isGhost` bằng `variant`, `size` (union literal).
- Mở rộng bằng **slots** (`leading`, `trailing`, `renderRow`) và **compound components** thay vì thêm cờ.
- Kiểm soát/không kiểm soát (controlled/uncontrolled) hỗ trợ cả hai cho input phức tạp.
- Forward `ref`, `className` (hợp nhất bằng `cn`), và thuộc tính DOM còn lại; mặc định a11y đúng (role, aria, focus ring, thao tác bàn phím).
- Không tự gọi `fetch`; không đọc global; không phụ thuộc router cụ thể (nhận `href` + `onNavigate` hoặc dùng adapter `LinkComponent`).

## 3. Mẫu code
```tsx
// packages/ui/src/data-table/index.tsx
export function DataTable<T>({ rows, getRowId, children }: DataTableProps<T>) { /* ... */ }
DataTable.Column = Column;       // <DataTable.Column id="status" header="Trạng thái" cell={(r)=>...} />
DataTable.Toolbar = Toolbar;     // slot cho bulk actions
DataTable.Empty = Empty;         // slot cho trạng thái rỗng
DataTable.Error = ErrorState;    // slot cho trạng thái lỗi

// dùng trong remote
<DataTable rows={rows} getRowId={(r)=>r.id}>
  <DataTable.Toolbar><BulkActions .../></DataTable.Toolbar>
  <DataTable.Column id="title" header="Tiêu đề" cell={(r)=>r.title} sortable />
  <DataTable.Empty>Chưa có hồ sơ nào</DataTable.Empty>
</DataTable>
```
Bảng/form/dialog/toast là bốn thành phần được tái sử dụng nhiều nhất trong cockpit nghiệp vụ → đầu tư vào chúng trước (virtualization, chọn nhiều dòng, bulk action, trạng thái lỗi từng dòng).

## 4. Dữ liệu vào component
Component nhận **dữ liệu đã chuẩn hoá** và callback; adapter ở feature chuyển từ DTO sang view model. Nhờ vậy cùng một `DataTable` phục vụ hồ sơ, tác vụ, audit log mà không đổi mã.
Form: schema (zod/valibot) là nguồn sự thật cho validate + kiểu + thông báo lỗi; field component chỉ hiển thị.

## 5. Phiên bản & phát hành
- `packages/ui` dùng semver + changeset; thay đổi breaking cần codemod nếu có thể.
- Chia sẻ qua MF `shared` (singleton) khi cần cập nhật đồng loạt, hoặc qua npm khi muốn cố định theo từng remote — chọn một chiến lược cho mỗi package và ghi vào ADR.
- Tree-shaking: export có tên, `sideEffects: false`, build ESM.

## 6. Kiểm chứng
Storybook (mọi trạng thái: default/loading/empty/error/disabled/long-text/RTL) + `@storybook/addon-a11y` + Playwright component test + visual regression (Chromatic/Loki). Component không có story = chưa hoàn thành.


# Microfrontend React Platform

> **Phạm vi áp dụng:** Xây dựng microfrontend React 19 trên nền Module Federation 2.0 (shell + remote) cho cockpit/UI của BPMP Platform — chia remote theo domain, share dependency singleton, manifest discovery, error boundary cách ly từng remote, giao tiếp liên remote qua contract, auth/i18n/telemetry dùng chung, tái sử dụng component tối đa (design system, headless, compound), lazy loading và ngân sách bundle. Áp dụng khi người dùng nhắc microfrontend, MFE, module federation, shell, remote, host, single-spa, design system, thư viện component dùng chung, tách frontend thành nhiều app, hoặc muốn tái sử dụng component giữa nhiều ứng dụng — kể cả khi họ chỉ nói "tách UI ra nhiều team".

Nguyên tắc cốt lõi: **remote triển khai độc lập, nhưng người dùng chỉ thấy một ứng dụng liền mạch**. Mọi quyết định dưới đây phục vụ ba điều đó: độc lập deploy, trải nghiệm liền mạch, và lỗi một remote không kéo sập cả trang.

## 1. Khi nào nên (và không nên) tách MFE
Tách khi có ≥ 2 team triển khai độc lập, hoặc domain có vòng đời release khác nhau, hoặc nhiều ứng dụng (nội bộ / toàn hàng / khách hàng) cần dùng lại tính năng. **Không tách** chỉ vì "thời thượng": một team + một domain → monolith frontend theo feature slice là đủ và nhanh hơn. Ranh giới remote = ranh giới domain/bounded context (khớp với service backend), không phải ranh giới kỹ thuật (header, footer).

## 2. Kiến trúc chuẩn
- **Shell (host)**: routing cấp cao, layout, auth session, i18n, theme, telemetry, error boundary, nạp remote. *Không chứa nghiệp vụ.*
- **Remote `mfe-<domain>`**: expose một **route module** (cả trang/feature) và tuỳ chọn vài **widget** có contract rõ. Mỗi remote có API/BFF và bounded context riêng.
- **Packages dùng chung** (xem `bpmp-mfe-blueprint/references/repo-structure.md`): `ui`, `tokens`, `api-client`, `app-kit`.
- Công nghệ nền (kiểm tra phiên bản hiện hành trước khi chốt): Module Federation 2.0 ổn định, chạy trên Rspack/webpack/Vite (`@module-federation/enhanced`, `@module-federation/vite`); React 19; React Compiler 1.0 (bật ở build, kèm `eslint-plugin-react-hooks`); TanStack Query/Router; TypeScript strict. Vite cần Node ^20.19 hoặc ≥ 22.12.

## 3. Module Federation 2.0 — cấu hình và quy tắc
Chi tiết + mẫu config: `references/module-federation.md`. Tóm lược:
1. **Manifest discovery**: host nạp `mf-manifest.json` của remote lúc runtime (URL lấy từ config/registry, không hard-code vào bundle) → đổi phiên bản remote không cần build lại host.
2. **Share singleton** cho thư viện có trạng thái: `react`, `react-dom`, router, `@tanstack/react-query`, `@bpmp/app-kit`; đặt `requiredVersion` theo semver range; remote không tự bundle bản React riêng.
3. **Type hints động**: bật sinh type của remote để host có autocomplete và build fail khi contract expose đổi.
4. **Cách ly lỗi**: mỗi remote bọc trong `ErrorBoundary` + `Suspense`; nạp remote thất bại (mạng/404/phiên bản lệch) → hiển thị UI thay thế có nút "Thử lại" và vẫn giữ điều hướng của shell.
5. **Preload thông minh**: preload remote theo ý định (hover menu, route kế tiếp) bằng API preload của runtime; không nạp tất cả lúc khởi động.
6. **CSS cô lập**: design token qua CSS variables ở shell; style remote dùng CSS Modules/`@layer` hoặc Tailwind với prefix; không selector toàn cục.

## 4. Giao tiếp giữa các remote (giữ loose coupling)
Thứ tự ưu tiên: (1) **URL** (route + query/hash — chia sẻ được, back/forward đúng), (2) **contract nhỏ qua `app-kit`** (session, locale, theme, feature flags – chỉ đọc), (3) **event bus typed** (`CustomEvent` hoặc emitter có schema; tên `domain.noun.verb`), (4) shared store — *tránh*, vì nó là coupling dữ liệu trá hình. Remote A không import code của remote B; cần dùng lại → đưa phần chung lên `packages/`.

## 5. Tái sử dụng component tối đa
Tháp tái sử dụng (từ ổn định nhất đến thay đổi nhiều nhất):
1. **tokens** (màu, spacing, typography, radius, motion) — dùng chung cho mọi app, kể cả app không phải React.
2. **headless primitives** (Radix/React Aria/Ark: Dialog, Combobox, Tabs…) — hành vi + a11y, không gắn style.
3. **ui components** (Button, DataTable, Form fields, Toast) — styled theo tokens, API nhỏ, hỗ trợ composition (compound components + slots) thay vì thêm prop cờ.
4. **feature widgets** (CaseTimeline, TaskList) — chỉ chia sẻ khi ≥ 2 remote thực sự dùng, expose qua MF kèm contract props + schema.
Quy tắc: component trong `ui` không gọi API, không biết nghiệp vụ; dữ liệu vào bằng props; hành vi mở rộng bằng `render props/slots`. Mỗi component có Storybook story + test a11y + visual regression. Chi tiết: `references/component-reuse.md`.

## 6. Dữ liệu & mạng ở frontend
- Server state = TanStack Query: cache key theo contract, `staleTime` có chủ đích, dedupe tự động, `prefetch` ở route loader/hover.
- Gom round-trip: mỗi màn hình dựa vào **một** endpoint tổng hợp (BFF/projection) thay vì 5 lời gọi tuần tự; song song hoá các lời gọi độc lập; tránh waterfall (loader cấp route nạp dữ liệu *cùng lúc* với nạp code remote).
- Mutation dùng optimistic update có rollback; danh sách dài dùng virtualization + keyset pagination (xem `perf-db-network`, `clean-responsive-ui`).

## 7. Auth, i18n, telemetry dùng chung
- Auth ở shell (OIDC; token trong bộ nhớ hoặc cookie `HttpOnly` qua BFF, không để refresh token trong `localStorage`); remote lấy `session` qua `app-kit`, không tự đăng nhập.
- Quyền hiển thị UI = *gợi ý UX* dựa trên claims/permission do server trả; quyền thật luôn được server kiểm tra.
- i18n: namespace theo remote, nạp lazy; ICU message format.
- Telemetry: OpenTelemetry web, `traceparent` đi theo mọi request, tag `remote.name` + `remote.version`; báo lỗi runtime kèm phiên bản remote.

## 8. Ngân sách hiệu năng (đặt làm cổng CI)
Shell JS ban đầu ≤ ~150 KB gzip; mỗi remote route ≤ ~100–150 KB gzip (không tính shared); LCP ≤ 2.5 s, INP ≤ 200 ms, CLS ≤ 0.1 trên thiết bị tầm trung. Dùng `size-limit`/Rsdoctor/`source-map-explorer`; chặn import cả thư viện (`lodash` → `lodash-es` từng hàm, icon theo tên).

## 9. Chống lỗi thường gặp
Hai bản React (kiểm `singleton`/`strictVersion`); remote đổi tên export làm host vỡ (dùng type hints + contract test); CSS rò rỉ giữa remote; remote tự giữ global state; host phụ thuộc thứ tự nạp remote; không có phương án khi remote không tải được. Mỗi mục có chỗ xử lý ở các phần trên — khi review, kiểm từng mục.

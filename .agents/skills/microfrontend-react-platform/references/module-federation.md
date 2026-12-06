# Module Federation 2.0 — mẫu cấu hình & vận hành

## Mục lục
1. Host (shell) với Vite
2. Remote với Vite
3. Nạp remote có cách ly lỗi
4. Registry/manifest & rollout
5. Rspack/webpack
6. Kiểm thử & kiểm tra

> Các tên option có thể thay đổi giữa phiên bản — đối chiếu tài liệu của `@module-federation/vite` / `@module-federation/enhanced` đang dùng trước khi sao chép.

## 1. Host (shell) — Vite
```ts
// apps/shell/vite.config.ts
import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import { federation } from '@module-federation/vite';

export default defineConfig({
  plugins: [
    react({ babel: { plugins: [['babel-plugin-react-compiler', {}]] } }),
    federation({
      name: 'shell',
      // remote khai báo động lúc runtime (xem mục 3/4), không cố định URL ở đây
      remotes: {},
      shared: {
        react:               { singleton: true, requiredVersion: '^19.0.0' },
        'react-dom':         { singleton: true, requiredVersion: '^19.0.0' },
        '@tanstack/react-query': { singleton: true },
        '@bpmp/app-kit':     { singleton: true },
      },
    }),
  ],
  build: { target: 'es2022' },
});
```

## 2. Remote — Vite
```ts
// apps/mfe-cases/vite.config.ts
federation({
  name: 'mfeCases',
  filename: 'remoteEntry.js',
  manifest: true,                         // sinh mf-manifest.json
  exposes: {
    './routes': './src/app/routes.tsx',   // route module (trang đầy đủ)
    './CaseSummary': './src/features/case-summary/index.ts', // widget có contract
  },
  shared: { /* giống host, singleton cho react/react-dom/query/app-kit */ },
  dts: true,                              // type hints cho host
});
```
- `server.origin` + CORS đúng khi dev; production phục vụ qua CDN với `Cache-Control: immutable` cho file băm, và **no-cache cho `mf-manifest.json`**.

## 3. Nạp remote có cách ly lỗi
```tsx
// packages/app-kit/src/remote.tsx
import { loadRemote } from '@module-federation/runtime';
import { lazy, Suspense } from 'react';

export function remoteComponent<P>(id: string, fallback: React.ReactNode) {
  const Lazy = lazy(async () => {
    const mod = await loadRemote<{ default: React.ComponentType<P> }>(id);
    if (!mod) throw new RemoteLoadError(id);       // loadRemote có thể trả null
    return mod;
  });
  return function Remote(props: P) {
    return (
      <RemoteErrorBoundary id={id} onRetry={() => location.reload()}>
        <Suspense fallback={fallback}><Lazy {...(props as any)} /></Suspense>
      </RemoteErrorBoundary>
    );
  };
}
```
`RemoteErrorBoundary` hiển thị thông điệp thân thiện + nút "Thử lại" + gửi telemetry (`remote.name`, `error.type`). Không để lỗi nuốt im lặng (xem `error-handling-no-exception`).

## 4. Registry/manifest & rollout
- Host đọc danh sách remote từ một endpoint cấu hình (`/api/mfe-registry` → `{ name, manifestUrl, version, channel }`), gọi `registerRemotes` lúc khởi động. Đổi version = đổi registry, không build lại host.
- Rollout an toàn: canary theo cohort/feature flag; giữ N-1 phiên bản; rollback = trỏ registry về version cũ.
- Tương thích: remote công bố `contractVersion` (props/event); host từ chối nạp nếu lệch major và hiện fallback.

## 5. Rspack/webpack
Dùng `@module-federation/enhanced/rspack` (hoặc `/webpack`): cấu hình `ModuleFederationPlugin` tương tự; chuyển từ webpack sang Rspack thường chỉ đổi import plugin. Rspack cho build nhanh hơn đáng kể ở monorepo lớn.

## 6. Kiểm thử & kiểm tra
- Contract test: host render remote bằng mock manifest; kiểm props/event schema.
- E2E (Playwright): kịch bản "remote down" → shell vẫn điều hướng, hiện fallback.
- Kiểm bundle: không thấy `react` xuất hiện trong chunk remote (chứng tỏ share hoạt động); CI chặn khi vượt ngân sách.

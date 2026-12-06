# Bộ hướng dẫn kỹ thuật BPMP — Microfrontend & Microservice

Đọc `bpmp-mfe-blueprint/index.md` trước (bản đồ + project structure + Definition of Done), sau đó mở tài liệu chuyên sâu theo nhu cầu.

| Tài liệu | Nội dung chính |
|---|---|
| [bpmp-mfe-blueprint](bpmp-mfe-blueprint/index.md) | Bối cảnh BPMP, quy trình làm việc, project structure monorepo, convention Java/Go/Rust/TS, Definition of Done |
| [microservice-loose-coupling](microservice-loose-coupling/index.md) | Contract-first, outbox/inbox, idempotency, saga, anti-corruption layer, resilience |
| [microfrontend-react-platform](microfrontend-react-platform/index.md) | Shell/remote, Module Federation 2.0, tái sử dụng component, ngân sách bundle |
| [clean-responsive-ui](clean-responsive-ui/index.md) | Layout responsive, design token, 4 trạng thái UI, bảng lớn, form |
| [error-handling-no-exception](error-handling-no-exception/index.md) | Result type, không nuốt lỗi, RFC 9457, ánh xạ lỗi → UX |
| [perf-db-network](perf-db-network/index.md) | PostgreSQL, giảm round-trip, cache, bộ nhớ |
| [batch-bulk-operations](batch-bulk-operations/index.md) | Job bất đồng bộ, partial success, import/export lớn, UI bulk |
| [patterns-algorithms-selection](patterns-algorithms-selection/index.md) | Chọn design pattern, pattern phân tán, thuật toán |

Mỗi thư mục có `index.md` (nguyên tắc + checklist) và `references/` (mẫu code, SQL, cấu hình chi tiết).

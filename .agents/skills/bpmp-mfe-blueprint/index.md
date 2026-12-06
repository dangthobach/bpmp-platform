
# BPMP MFE + Microservice Blueprint

> **Phạm vi áp dụng:** Tài liệu điều phối (hub) cho mọi việc xây dựng microfrontend + microservice gắn với BPMP Platform — định hình bounded context, ranh giới service, project structure monorepo hiện đại, convention code (Java/Spring, Go, Rust, TypeScript/React), Definition of Done. Đọc tài liệu này ĐẦU TIÊN khi người dùng nhắc đến bpmp, microfrontend, microservice, shell/remote, cockpit UI, human-runtime, gateway, projection service, cấu trúc dự án, convention, code review, hoặc muốn scaffold/triển khai một service/module mới, kể cả khi họ không nói rõ "kiến trúc". Tài liệu này chỉ đường sang các tài liệu chuyên sâu còn lại trong bộ.

Tài liệu này là "bản đồ": nó cho Claude biết hệ thống trông như thế nào, đặt code ở đâu, và khi nào phải mở tài liệu chuyên sâu nào. Mục tiêu cuối: mỗi service/module sinh ra **độc lập triển khai, thay thế được, nhanh, và không làm hỏng trải nghiệm người dùng khi có lỗi**.

## 1. Bối cảnh BPMP cần nắm
- BA mô hình BPMN/DMN/CMMN → Rust compiler biên dịch AOT thành WIR đã ký → Rust Engine là nơi duy nhất thực thi (Raft + RocksDB giữ trạng thái authoritative).
- Kafka/Redpanda chỉ chở **integration event sau commit**; PostgreSQL phục vụ read model/bounded context; Go cho gateway, human-runtime, projection; React 19 cho cockpit UI.
- Hệ quả thiết kế: service ngoài engine **không bao giờ** ghi trực tiếp vào state của engine. Chúng gửi command qua API của engine và nhận kết quả qua event/projection. Đây là lý do cần contract-first và anti-corruption layer (xem `microservice-loose-coupling`).
- Nếu repo thực tế khác mô tả này (đổi tên service, pivot sang shadow/verification…), đọc repo/README trước và ưu tiên thực tế.

## 2. Quy trình làm việc (áp dụng cho mọi yêu cầu)
1. **Xác định loại thay đổi**: UI module (remote) / service backend / contract / hạ tầng chung.
2. **Chốt ranh giới trước khi code**: module này sở hữu dữ liệu nào? Ai là consumer? Contract nằm ở đâu? Nếu chưa trả lời được thì dừng và hỏi/đề xuất.
3. **Chọn tài liệu chuyên sâu** theo bảng dưới, đọc `index.md` của chúng trước khi viết code.
4. **Scaffold đúng cấu trúc** (xem `references/repo-structure.md`).
5. **Tự kiểm bằng Definition of Done** (mục 5) trước khi giao.

| Nhu cầu | Tài liệu |
|---|---|
| Tách service, contract, event, resilience, versioning | [microservice-loose-coupling](../microservice-loose-coupling/index.md) |
| Shell/remote, Module Federation, share dependency, component reuse | [microfrontend-react-platform](../microfrontend-react-platform/index.md) |
| Giao diện sạch, responsive, trạng thái loading/empty/error, bảng/form | [clean-responsive-ui](../clean-responsive-ui/index.md) |
| Không throw lung tung, không nuốt lỗi, lỗi → UX | [error-handling-no-exception](../error-handling-no-exception/index.md) |
| SQL, index, N+1, cache, giảm round-trip, bộ nhớ | [perf-db-network](../perf-db-network/index.md) |
| Import/export, bulk action, job dài, partial success | [batch-bulk-operations](../batch-bulk-operations/index.md) |
| Chọn design pattern / thuật toán cho bài toán cụ thể | [patterns-algorithms-selection](../patterns-algorithms-selection/index.md) |

Nếu bạn còn dùng bộ tài liệu/skill cá nhân đã có (`clean-architecture-webapp`, `design-patterns-apply`, `common-lib-base`, `stream-batch-processing`, `memory-optimization`), dùng kèm: chúng giữ phần chi tiết đa ngôn ngữ; bộ này thêm lớp MFE/microservice/BPMP.

## 3. Nguyên tắc nền (đúng cho mọi ngôn ngữ)
- **Contract trước, code sau**: OpenAPI/Protobuf/AsyncAPI/JSON Schema nằm trong `contracts/`, sinh code client/server từ đó. Không viết DTO tay hai đầu.
- **Một service – một nguồn sự thật dữ liệu**: không chung database schema giữa service; chia sẻ qua API hoặc event.
- **Domain không biết framework**: logic nghiệp vụ là hàm/kiểu thuần, adapter mới chạm HTTP/DB/Kafka. Nhờ vậy test nhanh và thay công nghệ không đau.
- **Mặc định an toàn**: timeout mọi lời gọi ra ngoài, idempotency mọi command có side-effect, phân trang mọi danh sách, giới hạn kích thước mọi input.
- **Đo trước khi tối ưu, nhưng thiết kế để không phải tối ưu muộn**: thiết kế sẵn batch endpoint, keyset pagination, projection phục vụ UI — rẻ lúc đầu, đắt khi vá sau.
- **Tái sử dụng có kỷ luật**: chỉ gom thành thư viện chung khi đã có ≥ 2 nơi dùng *và* khái niệm ổn định; ưu tiên chia sẻ **contract + design token + headless component**, không chia sẻ domain model.

## 4. Convention (tóm tắt — chi tiết ở `references/conventions.md`)
- Commit: Conventional Commits; PR nhỏ, một mục đích; ADR cho quyết định kiến trúc (`docs/adr/NNNN-*.md`).
- Đặt tên: service `bpmp-<capability>-svc`, remote `mfe-<domain>`, package `@bpmp/<name>`, event `<domain>.<aggregate>.<past-tense-verb>.v1`.
- Công cụ bắt buộc trong CI: formatter + linter + type-check + test + contract-diff (breaking change detector). Lint là cổng chặn, không phải gợi ý.

## 5. Definition of Done (checklist tự kiểm)
- [ ] Contract đã cập nhật, không có breaking change (hoặc đã bump version + giữ tương thích)
- [ ] Mọi đường lỗi có kiểu lỗi tường minh và hiển thị được cho người dùng (không `catch` rỗng, không `unwrap`/panic ngoài khởi tạo)
- [ ] Không N+1, không `SELECT *`, không list không phân trang; đã `EXPLAIN` truy vấn mới
- [ ] Gọi ngoài có timeout + retry có giới hạn + idempotency
- [ ] UI có đủ 4 trạng thái (loading/empty/error/success), dùng được trên mobile, bàn phím, screen reader cơ bản
- [ ] Có test: domain (unit), adapter (integration/Testcontainers), contract, và ít nhất một luồng UI quan trọng
- [ ] Có log/metric/trace gắn correlation-id; không log dữ liệu nhạy cảm
- [ ] Bundle/size/latency nằm trong ngân sách (xem `perf-db-network`)

## 6. Khi yêu cầu mơ hồ
Đề xuất phương án mặc định + nêu giả định trong một đoạn ngắn, rồi làm; chỉ hỏi lại khi lựa chọn không thể đảo ngược (ranh giới dữ liệu, tên contract công khai).

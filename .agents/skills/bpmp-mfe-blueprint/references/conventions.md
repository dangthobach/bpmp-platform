# Convention theo ngôn ngữ

## Mục lục
1. Chung
2. Java 21+/Spring
3. Go
4. Rust
5. TypeScript/React
6. API & event
7. Git & review

## 1. Chung
- Tên nói rõ ý định; hàm làm một việc; hàm > 40 dòng hoặc > 3 mức lồng nhau thì tách.
- Không comment giải thích *cái gì* (code tự nói); comment *vì sao* và ràng buộc ẩn.
- Không magic number/string: hằng số có tên, cấu hình qua env/typed config, validate lúc khởi động (fail fast ở boot, không fail giữa request).
- Thời gian dùng UTC + ISO-8601; tiền dùng số nguyên đơn vị nhỏ nhất hoặc decimal, không float.
- ID: UUIDv7 (sắp theo thời gian → index B-tree thân thiện) trừ khi có lý do khác.

## 2. Java 21+/Spring
- Format: Spotless (google-java-format hoặc palantir), lint: Error Prone + SpotBugs + Checkstyle tối thiểu.
- Dùng `record` cho DTO/value object, `sealed interface` cho kết quả/lỗi, pattern matching `switch` thay chuỗi `if instanceof`.
- Constructor injection duy nhất; không `@Autowired` field; không logic trong controller.
- `@Transactional` ở tầng application, ngắn, không gọi HTTP bên trong transaction.
- Không trả `null` từ API công khai: `Optional` cho "có thể vắng", kiểu `Result`/sealed cho "có thể lỗi nghiệp vụ".
- Entity JPA không ra khỏi tầng infrastructure; map sang record. Tắt `open-in-view`.
- Test: JUnit 5 + AssertJ + Testcontainers; ArchUnit/Modulith verify ranh giới.

## 3. Go
- `gofmt`/`goimports`, `golangci-lint` (errcheck, staticcheck, govet, revive, gosec, errorlint, contextcheck, bodyclose).
- `context.Context` tham số đầu cho mọi hàm I/O; không lưu context trong struct.
- Lỗi là giá trị: wrap bằng `%w`, so sánh bằng `errors.Is/As`; không `panic` ngoài `main`/init; không bỏ qua lỗi bằng `_`.
- Interface nhỏ, đặt ở nơi dùng; trả về struct, nhận interface.
- Goroutine luôn có chủ sở hữu và đường dừng (`errgroup`, context cancel); không leak.
- Truy vấn: `sqlc` + `pgx`; không string-concat SQL.

## 4. Rust
- `rustfmt`, `clippy -D warnings` với nhóm `clippy::pedantic` chọn lọc; `cargo deny` (license/advisory), `cargo audit`.
- Cấm `unwrap()/expect()/panic!/indexing` trong code production: bật lint `clippy::unwrap_used`, `clippy::expect_used`, `clippy::panic`, `clippy::indexing_slicing` ở mức deny (cho phép trong test).
- Kiểu newtype cho ID/đơn vị; `#[non_exhaustive]` cho enum lỗi công khai.
- Tránh `clone()` để "vượt" borrow checker; dùng `Arc`/`Cow`/tham chiếu có chủ đích.

## 5. TypeScript/React
- Biome hoặc ESLint (flat config) + Prettier; `eslint-plugin-react-hooks` (đã gồm luật của React Compiler), `typescript-eslint` strict.
- Không `any`; dữ liệu ngoài biên (API, localStorage, postMessage) parse qua schema (zod/valibot) rồi mới vào domain.
- Component: hàm thuần, props nhỏ, composition thay vì cờ boolean chồng chéo; không `useEffect` để đồng bộ state suy ra được.
- Server state = TanStack Query; client state tối thiểu (URL là state nếu chia sẻ được); form = React Hook Form/Actions + schema.
- Tên file: `kebab-case`; component `PascalCase`; hook `useXxx`; export có tên (tránh default export, trừ module được federation expose).

## 6. API & event
- REST: danh từ số nhiều, `GET` an toàn/idempotent, `PUT`/`DELETE` idempotent, `POST` kèm `Idempotency-Key` khi tạo tài nguyên/chạy lệnh.
- Lỗi: RFC 9457 `application/problem+json` với `type`, `title`, `status`, `detail`, `code`, `traceId`, `errors[]` (xem `error-handling-no-exception`).
- Phân trang: keyset (`cursor`, `limit` ≤ 200), kèm `nextCursor`; không `offset` lớn.
- Event: envelope CloudEvents (`id`, `source`, `type`, `time`, `subject`, `dataschema`), payload là *fact đã xảy ra*, thêm field tương thích ngược.

## 7. Git & review
- Branch ngắn hạn, trunk-based; feature flag cho tính năng chưa xong.
- PR ≤ ~400 dòng thay đổi logic; mô tả: vấn đề → giải pháp → rủi ro → cách kiểm.
- Reviewer kiểm theo Definition of Done trong `bpmp-mfe-blueprint/index.md`.

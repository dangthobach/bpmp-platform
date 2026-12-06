
# Error Handling: không exception lọt, không nuốt lỗi

> **Phạm vi áp dụng:** Thiết kế xử lý lỗi không để exception/panic lọt ra ngoài và không nuốt lỗi gây hỏng trải nghiệm người dùng, cho Java 21/Spring, Go, Rust và TypeScript/React trong hệ thống BPMP — Result/sealed type, phân loại lỗi (domain/validation/transient/bug), RFC 9457 problem+json, ánh xạ lỗi sang UX, error boundary, retry/idempotent, quan sát lỗi. Áp dụng khi người dùng nói về exception, try/catch, panic, unwrap, "nuốt lỗi", xử lý lỗi, validate input, null, lỗi hiển thị cho người dùng, "logic không được lỗi", độ tin cậy/robust, hoặc khi review code có khả năng ném lỗi — kể cả khi họ chỉ nhờ viết hàm/endpoint mới.

Hai mục tiêu thoạt nhìn mâu thuẫn nhưng cùng một nguyên tắc: **mọi lỗi dự đoán được là một giá trị trả về có kiểu, và mọi giá trị lỗi đều đến được đúng người cần biết**. Lỗi không dự đoán được (bug) thì thất bại *to và sớm* ở biên hệ thống, được ghi lại, và người dùng nhận thông báo an toàn kèm mã tham chiếu.

"Không xảy ra exception" không có nghĩa là giấu lỗi — nó nghĩa là **không dùng exception cho luồng điều khiển bình thường** và **chặn ở biên** những gì không lường trước.

## 1. Phân loại lỗi (quyết định cách xử lý)
| Loại | Ví dụ | Biểu diễn | Xử lý | Người dùng thấy |
|---|---|---|---|---|
| Validation | field sai định dạng | `Result` lỗi + danh sách field | trả ngay, không retry | lỗi cạnh field |
| Domain/Business | hồ sơ đã đóng, vượt hạn mức | `Result` lỗi domain (sealed/enum) | trả ngay | thông điệp nghiệp vụ + hành động |
| Not found / Conflict | không có tài nguyên, phiên bản lệch | lỗi domain | trả ngay | "Không tìm thấy"/"Đã bị người khác sửa — tải lại" |
| Transient | timeout, 503, deadlock, mất kết nối | lỗi có `retryable=true` | retry backoff (nếu idempotent) | "Thử lại" hoặc tự thử lại |
| Authz/Authn | hết phiên, thiếu quyền | lỗi riêng | không retry | đăng nhập lại / không có quyền |
| Bug / invariant bị phá | null bất ngờ, index ngoài mảng | panic/exception bắt ở **biên** | log đầy đủ + alert | "Lỗi hệ thống, mã `traceId`" |

## 2. Quy tắc vàng
1. **Biên rõ ràng**: parse & validate dữ liệu ở rìa (HTTP handler, consumer, form) thành kiểu domain hợp lệ ("parse, don't validate"); bên trong domain không cần kiểm lại và không thể nhận trạng thái bất hợp lệ.
2. **Lỗi dự đoán được = giá trị** (`Result<T,E>`, sealed interface, `(T, error)`); *không* ném exception cho "không tìm thấy"/"không hợp lệ".
3. **Không nuốt lỗi**: cấm `catch {}` rỗng, `_ = err`, `.ok()` bỏ lỗi, `catch(e){ console.log(e) }` rồi đi tiếp. Mỗi chỗ bắt lỗi phải làm **một** trong: xử lý thật sự (khôi phục/fallback có đánh dấu), chuyển đổi thành lỗi cấp cao hơn (giữ `cause`), hoặc trả lên. Ghi log **một lần** ở nơi cuối cùng xử lý (tránh log trùng ở mỗi tầng).
4. **Giữ ngữ cảnh**: wrap lỗi kèm `cause` + thông tin (id, thao tác); không làm mất stack/nguyên nhân gốc.
5. **Fallback phải trung thực**: khi dùng dữ liệu cache/giá trị mặc định, đánh dấu `stale`/`degraded` để UI hiển thị đúng ("Dữ liệu cập nhật lúc 10:02"), không giả vờ như bình thường.
6. **Thất bại một phần ≠ thất bại toàn bộ**: thao tác nhiều mục trả kết quả từng mục (xem `batch-bulk-operations`).
7. **Chặn ở biên cuối**: một handler/middleware toàn cục (HTTP, consumer, `ErrorBoundary`, `window.onunhandledrejection`) biến mọi thứ lọt qua thành phản hồi an toàn có `traceId` — người dùng không bao giờ thấy stack trace, màn hình trắng, hay spinner vô hạn.
8. **An toàn khi lặp lại**: lỗi retry-được chỉ khi thao tác idempotent (Idempotency-Key). Retry có giới hạn, jitter.
9. **Phòng bằng kiểu và lint**: bật lint cấm `unwrap`/`any`/catch rỗng; null-safety; kiểu `NonEmpty`, `Email`, `CaseId` thay chuỗi trần.

## 3. Hợp đồng lỗi trên dây (HTTP) — RFC 9457
```json
{
  "type": "https://errors.bpmp.example/case/already-closed",
  "title": "Hồ sơ đã đóng",
  "status": 409,
  "code": "CASE_ALREADY_CLOSED",
  "detail": "Hồ sơ 8F2A đã đóng lúc 10:02 nên không thể thêm tài liệu.",
  "traceId": "4bf92f3577b34da6a3ce929d0e0e4736",
  "retryable": false,
  "errors": [{ "pointer": "/documents/0", "detail": "..." }]
}
```
`code` ổn định (máy đọc), `title/detail` cho người đọc (i18n phía client dựa vào `code`), `traceId` để tra log, `retryable` cho phép client tự quyết. Không lộ SQL/stack/đường dẫn nội bộ. Event/consumer: lỗi xử lý → DLQ kèm `error.code`.

## 4. Cách làm theo ngôn ngữ
Mẫu code đầy đủ ở `references/per-language.md`. Tóm tắt:
- **Java 21**: `sealed interface Result<T,E>` + `record`; pattern-matching `switch` buộc xử lý đủ nhánh; `@RestControllerAdvice` là biên cuối; exception chỉ cho bug/infra, bắt ở advice.
- **Go**: `(T, error)` + `%w`, sentinel/typed error qua `errors.Is/As`; `recover` chỉ ở middleware biên; lint `errcheck`/`errorlint`.
- **Rust**: `Result<T, E>` + `thiserror`; cấm `unwrap/expect/panic/indexing` bằng clippy; `anyhow` chỉ ở `main`; panic hook + `catch_unwind` ở biên server nếu cần.
- **TypeScript/React**: `Result` dạng discriminated union ở `api-client`; `ErrorBoundary` theo vùng; TanStack Query `onError` toàn cục + cục bộ; không để Promise bị bỏ rơi.

## 5. Lỗi → trải nghiệm người dùng
Bảng ánh xạ `code`/loại → thông điệp, biểu tượng, hành động, vị trí hiển thị (inline/toast/trang): `references/error-to-ux.md`. Nguyên tắc: lỗi **gần nơi gây ra nó**, **nói được việc cần làm**, **không mất dữ liệu người dùng đã nhập**, **không đổ lỗi**.

## 6. Quan sát & cảnh báo
Mỗi lỗi có `traceId` xuyên suốt UI → gateway → service → consumer. Đếm theo `code` và loại (metric), chỉ alert trên *bug* và tỉ lệ transient bất thường, không alert trên lỗi nghiệp vụ bình thường. Log có cấu trúc, che dữ liệu nhạy cảm (PII, số tài khoản, token).

## 7. Checklist review
- [ ] Không còn catch rỗng / bỏ qua lỗi / `unwrap` ngoài test & khởi tạo
- [ ] Mọi đường lỗi có kiểu, được map sang HTTP/UX, có `traceId`
- [ ] Input ngoài biên đã parse thành kiểu hợp lệ
- [ ] Có biên cuối chặn lỗi không lường trước
- [ ] Fallback đánh dấu `stale/degraded`; retry chỉ cho idempotent
- [ ] Test cho nhánh lỗi (không chỉ happy path), kể cả timeout & dữ liệu xấu

# Mẫu xử lý lỗi theo ngôn ngữ

## Mục lục
1. Java 21 + Spring
2. Go
3. Rust
4. TypeScript / React

## 1. Java 21 + Spring
```java
public sealed interface Result<T, E> {
  record Ok<T, E>(T value) implements Result<T, E> {}
  record Err<T, E>(E error) implements Result<T, E> {}
  default <U> Result<U, E> map(java.util.function.Function<T, U> f) {
    return switch (this) { case Ok<T,E> ok -> new Ok<>(f.apply(ok.value())); case Err<T,E> e -> new Err<>(e.error()); };
  }
  default <U> Result<U, E> flatMap(java.util.function.Function<T, Result<U, E>> f) {
    return switch (this) { case Ok<T,E> ok -> f.apply(ok.value()); case Err<T,E> e -> new Err<>(e.error()); };
  }
}

public sealed interface CaseError {
  record NotFound(CaseId id) implements CaseError {}
  record AlreadyClosed(CaseId id, Instant closedAt) implements CaseError {}
  record Invalid(List<FieldError> fields) implements CaseError {}
  record Unavailable(String upstream) implements CaseError {}       // transient
}

// Use case: không ném exception cho lỗi dự đoán được
public Result<CaseView, CaseError> addDocument(AddDocument cmd) {
  return repo.find(cmd.caseId())
      .<Result<Case, CaseError>>map(Result.Ok::new)
      .orElseGet(() -> new Result.Err<>(new CaseError.NotFound(cmd.caseId())))
      .flatMap(c -> c.addDocument(cmd.doc()))        // domain trả Result
      .map(mapper::toView);
}

// Controller: switch đầy đủ nhánh (compiler ép), map sang ProblemDetail
return switch (service.addDocument(cmd)) {
  case Result.Ok<CaseView, CaseError>(var v) -> ResponseEntity.ok(v);
  case Result.Err<CaseView, CaseError>(var e) -> problems.toResponse(e);   // 404/409/422/503 + traceId
};
```
- Biên cuối: `@RestControllerAdvice` xử lý `Exception` còn sót → `ProblemDetail` 500 với `traceId`, log ERROR một lần; bật `spring.mvc.problemdetails.enabled=true`.
- Kafka consumer: `DefaultErrorHandler` + DLQ; `ErrorHandlingDeserializer`.
- Tránh `@Transactional` rollback ngầm do exception bị nuốt: kiểm cờ `rollbackFor`, không bắt exception rồi bỏ trong transaction.
- `Optional` chỉ cho "có thể vắng" ở giá trị trả về, không làm field/tham số.

## 2. Go
```go
type Kind int
const ( KindInvalid Kind = iota+1; KindNotFound; KindConflict; KindTransient; KindInternal )

type Error struct { Kind Kind; Code string; Msg string; Fields []FieldError; Err error }
func (e *Error) Error() string { return e.Code + ": " + e.Msg }
func (e *Error) Unwrap() error { return e.Err }

func (s *Service) AddDocument(ctx context.Context, cmd AddDocument) (CaseView, error) {
  c, err := s.repo.Find(ctx, cmd.CaseID)
  if err != nil { return CaseView{}, fmt.Errorf("add document: find case %s: %w", cmd.CaseID, err) }
  if c.Closed() { return CaseView{}, &Error{Kind: KindConflict, Code: "CASE_ALREADY_CLOSED", Msg: "case closed"} }
  ...
}
// Biên HTTP: errors.As(err, &appErr) → map Kind→status; lỗi không phải *Error → 500 + traceId
```
- Middleware `recover()` ở biên: log stack, trả 500 problem+json; không dùng `panic` làm luồng thường.
- Không bỏ lỗi: `golangci-lint` bật `errcheck`, `errorlint`; kiểm `defer rows.Close()`/`resp.Body.Close()` (`bodyclose`).
- Goroutine: dùng `errgroup`, trả lỗi đầu tiên và huỷ context; không `go func(){...}()` mà bỏ lỗi.

## 3. Rust
```rust
#[derive(Debug, thiserror::Error)]
pub enum CaseError {
    #[error("case {0} not found")] NotFound(CaseId),
    #[error("case {id} already closed")] AlreadyClosed { id: CaseId, closed_at: OffsetDateTime },
    #[error("invalid input")] Invalid(Vec<FieldError>),
    #[error("upstream unavailable: {0}")] Unavailable(&'static str),
    #[error(transparent)] Db(#[from] sqlx::Error),
}

pub async fn add_document(repo: &impl CaseRepo, cmd: AddDocument) -> Result<CaseView, CaseError> {
    let case = repo.find(cmd.case_id).await?.ok_or(CaseError::NotFound(cmd.case_id))?;
    let case = case.add_document(cmd.doc)?;               // domain trả Result
    Ok(case.into())
}
// Biên axum: impl IntoResponse for CaseError → problem+json (+traceId)
```
- `Cargo.toml`/`lib.rs`: `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]` (ngoại lệ trong `#[cfg(test)]`).
- Dùng `.get(i)`, `checked_add`, `try_from` thay vì index/ép kiểu có thể panic/tràn số.
- Biên server: `tower_http::catch_panic::CatchPanicLayer` để panic của handler thành 500 có kiểm soát; panic hook ghi log + metric.
- `anyhow::Context` chỉ ở `bin`; thư viện trả enum lỗi cụ thể để caller `match`.

## 4. TypeScript / React
```ts
export type Result<T, E> = { ok: true; value: T } | { ok: false; error: E };
export type ApiError = { code: string; title: string; detail?: string; status: number;
  traceId?: string; retryable: boolean; fields?: { pointer: string; detail: string }[] };

export async function call<T>(req: () => Promise<Response>, parse: (u: unknown) => T): Promise<Result<T, ApiError>> {
  try {
    const res = await req();
    if (!res.ok) return { ok: false, error: await toApiError(res) };       // đọc problem+json, có fallback
    return { ok: true, value: parse(await res.json()) };                    // parse bằng schema
  } catch (e) {
    return { ok: false, error: networkError(e) };                           // offline/timeout → retryable
  }
}
```
- TanStack Query: `queryFn` ném/ trả `ApiError` đã chuẩn hoá; `QueryCache({ onError })` cho telemetry toàn cục + `ErrorState` cục bộ cho UX.
- `ErrorBoundary` bao từng vùng (route, widget, remote); `window.addEventListener('unhandledrejection', ...)` ghi telemetry. Mỗi `async` handler trong event có `try/catch` hoặc đi qua `call()`; không để Promise rơi.
- `catch (e: unknown)` → thu hẹp kiểu; không `catch (e: any)`.
- Dữ liệu ngoài biên (API, `localStorage`, `postMessage`, query string) luôn qua schema trước khi dùng.

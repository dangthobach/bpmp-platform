# Gợi ý thư viện theo ngôn ngữ cho loose coupling

## Java 21+/Spring Boot
- HTTP client: `RestClient` (đồng bộ, hợp virtual threads) hoặc `WebClient` nếu đã reactive; timeout cấu hình rõ connect/read.
- Resilience4j: `TimeLimiter`, `Retry` (với `IntervalFunction.ofExponentialRandomBackoff`), `CircuitBreaker`, `Bulkhead` (semaphore).
- Outbox: Spring Modulith Events (externalization + event publication registry) hoặc bảng outbox tự quản + `@Scheduled`/Debezium.
- Kafka: `spring-kafka` với `DefaultErrorHandler` + `DeadLetterPublishingRecoverer`; `ErrorHandlingDeserializer` để poison message không giết consumer.
- Kiểm ranh giới: Spring Modulith `ApplicationModules.verify()` hoặc ArchUnit.

## Go
- HTTP: `net/http` + `http.Server` có `ReadHeaderTimeout/IdleTimeout`; client dùng chung `http.Client{Timeout}` với `Transport` tinh chỉnh (MaxIdleConnsPerHost).
- Resilience: `sony/gobreaker`, `cenkalti/backoff/v4` (hoặc tự viết 20 dòng), `golang.org/x/sync/errgroup`, `semaphore` cho bulkhead.
- Kafka: `franz-go` hoặc `segmentio/kafka-go`; commit offset thủ công sau commit DB.
- gRPC: deadline qua `context`, interceptor cho metadata/trace/lỗi; `buf` cho lint + breaking.
- DB: `pgx` pool + `sqlc`; outbox relay dùng `FOR UPDATE SKIP LOCKED`.

## Rust
- HTTP/gRPC: `axum` + `tower` (layer `TimeoutLayer`, `ConcurrencyLimitLayer`, `LoadShedLayer`, `RetryLayer`), `tonic`.
- Client: `reqwest` với timeout; `tower` retry policy chỉ cho idempotent.
- Kafka: `rdkafka` hoặc `rskafka`; `sqlx` (kiểm tra truy vấn lúc biên dịch) cho outbox.
- Backpressure tự nhiên bằng `tokio::sync::mpsc` bounded + `Semaphore`.

## Frontend (cho phía BFF/Node nếu có)
- Kiểu dữ liệu sinh từ contract (`openapi-typescript`, `@bufbuild/protobuf`); không khai báo lại tay.
- Mọi lời gọi qua `packages/api-client` trả `Result<T, ApiError>` (xem `error-handling-no-exception`).

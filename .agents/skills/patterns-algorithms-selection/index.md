
# Chọn Pattern & Thuật toán đúng chỗ

> **Phạm vi áp dụng:** Chọn và áp dụng đúng design pattern, pattern phân tán và thuật toán/cấu trúc dữ liệu để tối ưu mã nguồn cho microservice và microfrontend BPMP — Strategy/State/Chain/Specification/Builder/Adapter, Saga/Outbox/CQRS/BFF/Circuit Breaker/Strangler, frontend patterns (compound, headless, state machine, observer), và thuật toán (hash/set/map, heap, trie, sliding window, token bucket, LRU, bloom filter, topological sort, diff, consistent hashing). Áp dụng khi người dùng hỏi nên dùng pattern nào, refactor if/else dài, code lặp, tối ưu độ phức tạp thuật toán, chọn cấu trúc dữ liệu, rate limit, cache, tìm kiếm/lọc/sắp xếp lớn, hoặc review code "rối" — kể cả khi họ không nêu tên pattern.

Pattern là **thuốc cho một triệu chứng cụ thể**, không phải đồ trang trí. Quy trình: (1) gọi tên triệu chứng, (2) chọn pattern nhỏ nhất giải quyết nó, (3) kiểm lại bằng câu hỏi "code có đơn giản và dễ test hơn không?". Nếu không → bỏ pattern. Ưu tiên hàm thuần + kiểu dữ liệu tốt trước khi thêm lớp trừu tượng.

## 1. Triệu chứng → Pattern (cấp mã nguồn)
| Triệu chứng | Pattern | Ghi chú triển khai |
|---|---|---|
| `if/else`/`switch` dài chọn thuật toán theo loại | **Strategy** (map `key → hàm/handler`) | Java: `Map<Type, Handler>` hoặc sealed + `switch`; Go: map hàm; Rust: enum + `match` hoặc trait object |
| Hành vi đổi theo trạng thái, nhiều cờ boolean | **State / State machine** | Chuyển trạng thái hợp lệ định nghĩa tường minh; trạng thái bất hợp lệ không biểu diễn được (enum/sealed). Frontend: XState/reducer |
| Chuỗi kiểm tra/xử lý nối tiếp, có thể chen thêm bước | **Chain of Responsibility / Pipeline / Middleware** | Mỗi bước trả `Result`; dừng sớm khi lỗi |
| Điều kiện nghiệp vụ tổ hợp (AND/OR/NOT) | **Specification** | Kết hợp được, test riêng từng điều kiện, tái dùng làm filter SQL |
| Tạo đối tượng nhiều tham số tuỳ chọn, bất biến | **Builder** / named args / `record` + `with` | Validate ở `build()` trả `Result` |
| Tích hợp hệ thống ngoài/engine có mô hình khác | **Adapter / Anti-Corruption Layer** | Một chỗ duy nhất dịch mô hình (xem `microservice-loose-coupling`) |
| Cắt ngang (log, trace, quyền, retry) lặp ở nhiều nơi | **Decorator / AOP / middleware** | Java: Spring AOP/Interceptor; Go: handler wrapper; Rust: `tower::Layer` |
| Tạo họ đối tượng theo cấu hình | **Factory** (đăng ký theo key) | Tránh `new` rải rác; dễ mock |
| Nhiều bên cần phản ứng với sự kiện | **Observer / Event** | Trong tiến trình: event bus nội bộ; liên service: event Kafka qua outbox |
| Thao tác cần hoàn tác/lịch sử | **Command (+ Memento)** | Hữu ích cho "Hoàn tác" ở UI và audit |
| Cấu trúc cây/đệ quy (menu, org, rule) | **Composite** + **Visitor** | Duyệt không đệ quy sâu nếu cây lớn (dùng stack tường minh) |
| Logic lặp ở các service/ngôn ngữ | Dùng **contract + sinh mã**, không dùng kế thừa chung | Tránh shared lib chứa nghiệp vụ |
Cạm bẫy: Singleton giữ trạng thái; kế thừa sâu; Factory/Strategy cho đúng một biến thể; trừu tượng hoá khi mới có 1 nơi dùng.

## 2. Triệu chứng → Pattern (phân tán)
| Triệu chứng | Pattern |
|---|---|
| Ghi DB + phát event không đồng bộ được | **Transactional Outbox** (+ Inbox dedup) |
| Nhiều service cần nhất quán, có bước bù | **Saga** (orchestration khi phức tạp; dùng engine BPMP cho quy trình dài hạn) |
| Đọc/ghi có yêu cầu khác nhau, màn hình tổng hợp | **CQRS nhẹ** + projection/read model |
| UI cần ghép dữ liệu nhiều nguồn | **BFF / API Composition** |
| Upstream chậm/lỗi lan truyền | **Circuit Breaker + Bulkhead + Timeout + Retry-jitter** |
| Di chuyển dần khỏi hệ thống cũ | **Strangler Fig** (route từng phần sang service/remote mới) |
| Payload quá lớn đi qua hàng đợi | **Claim Check** (đẩy file lên storage, gửi tham chiếu) |
| Phân tải + gom kết quả | **Scatter-Gather** với deadline chung + trả phần thành công |
| Cùng yêu cầu gửi lại | **Idempotent Receiver / Idempotency-Key** |
| Quá tải | **Load Shedding / Rate Limiting / Backpressure** |
| Cần audit đầy đủ & tái dựng trạng thái | **Event Sourcing** — chỉ khi thật sự cần; chi phí vận hành cao |
Chi tiết, ví dụ và đánh đổi: `references/pattern-catalog.md`.

## 3. Frontend patterns
| Triệu chứng | Pattern |
|---|---|
| Component nhiều prop cờ | **Compound components + slots** |
| Cần hành vi + a11y, tự quyết style | **Headless component / hook** (Radix, React Aria) |
| Logic UI nhiều trạng thái (wizard, upload) | **State machine** (XState/`useReducer`) |
| Dữ liệu server lặp ở nhiều nơi | **Query cache** (TanStack Query) làm nguồn duy nhất |
| Trộn logic và hiển thị | **Hook/Container–Presenter** (logic ở hook, UI thuần) |
| Giao tiếp giữa các remote | **Typed event bus / URL state** |
| Lỗi cục bộ không được sập cả trang | **Error Boundary** theo vùng |
| Danh sách/đồ thị lớn | **Virtualization**, **windowing** |

## 4. Triệu chứng → Thuật toán / cấu trúc dữ liệu
| Bài toán | Chọn | Độ phức tạp / ghi chú |
|---|---|---|
| Tìm/khớp theo khoá, loại trùng | `HashMap/HashSet` | O(1) trung bình; thay vòng lặp lồng O(n²) |
| Join hai tập trong bộ nhớ | Dựng map từ tập nhỏ, duyệt tập lớn | O(n+m) thay vì O(n·m) |
| Top-K, hàng đợi ưu tiên, lập lịch | Heap (`PriorityQueue`, `BinaryHeap`) | O(n log k) |
| Tìm theo tiền tố, gợi ý, định tuyến đường dẫn | Trie / radix tree | O(độ dài khoá) |
| Cửa sổ trượt (rate, thống kê gần đây) | Sliding window / deque đơn điệu | O(n) |
| Giới hạn tốc độ | Token bucket / leaky bucket; sliding-window-counter (Redis) | O(1) mỗi request |
| Cache có giới hạn | LRU (map + danh sách liên kết) / TinyLFU | O(1) |
| Kiểm tra "chắc chắn không có" rẻ | Bloom filter | tiết kiệm tra cứu DB; có false positive |
| Phụ thuộc workflow/DAG, thứ tự build | Sắp xếp topo (Kahn) + phát hiện chu trình | O(V+E) |
| Phân phối khoá theo nút khi scale | Consistent hashing / rendezvous | giảm xáo trộn khi thêm/bớt nút |
| So sánh danh sách (diff, đồng bộ) | Duyệt hai con trỏ trên danh sách đã sắp; hash theo khoá | O(n) |
| Tìm kiếm trong dữ liệu đã sắp | Binary search / index B-tree | O(log n) |
| Khoảng thời gian chồng lấn | Sắp theo start + quét, interval tree | O(n log n) |
| Xử lý chuỗi lớn | Duyệt một lượt, tránh nối chuỗi trong vòng lặp (`StringBuilder`/`strings.Builder`) | tránh O(n²) |
| Sắp xếp ổn định nhiều khoá | Sort một lần với comparator tổ hợp | không sort lặp |
Quy tắc: **đo trước**; ưu tiên đổi cấu trúc dữ liệu/độ phức tạp (hiệu quả lớn) trước khi vi tối ưu; để DB làm việc của DB (lọc, sắp, tổng hợp) thay vì kéo dữ liệu về xử lý trong ứng dụng. Mã mẫu: `references/algorithms.md`.

## 5. Cách trả lời khi được nhờ "áp dụng pattern/thuật toán"
1. Nêu **triệu chứng** quan sát được trong code (không nêu pattern trước).
2. Đề xuất pattern/thuật toán tối thiểu + lý do + **đánh đổi**.
3. Cho mã trước/sau ngắn gọn bằng ngôn ngữ của người dùng; kiểm: đơn giản hơn? test dễ hơn? nhanh hơn (đo)?
4. Nếu pattern không đáng — nói thẳng và giữ giải pháp đơn giản.

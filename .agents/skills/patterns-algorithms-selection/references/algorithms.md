# Mẫu thuật toán thường dùng (giả mã/ngắn gọn)

## Mục lục
1. Join trong bộ nhớ bằng map
2. Token bucket
3. LRU cache
4. Sắp xếp topo (Kahn) + phát hiện chu trình
5. Sliding window rate limit (Redis)
6. Diff hai danh sách theo khoá
7. Chọn cấu trúc theo khối lượng

## 1. Join bằng map
```ts
// O(n+m) thay cho O(n*m)
const byId = new Map(users.map(u => [u.id, u]));
const rows = orders.flatMap(o => { const u = byId.get(o.userId); return u ? [{ ...o, userName: u.name }] : []; });
// phần tử không khớp phải được xử lý có chủ đích (ghi nhận, không bỏ im lặng)
```

## 2. Token bucket
```
state: tokens (≤ capacity), last_refill
allow(cost=1):
  now = clock(); tokens = min(capacity, tokens + (now-last_refill)*rate); last_refill = now
  if tokens >= cost: tokens -= cost; return true
  return false  (kèm Retry-After = (cost - tokens)/rate)
```
Cho phép bùng nổ ngắn (capacity) nhưng giữ tốc độ trung bình (rate). Phân tán: Lua script trong Redis để thao tác nguyên tử.

## 3. LRU cache
Map + danh sách liên kết đôi: `get` → chuyển lên đầu; `put` → thêm đầu, vượt `capacity` thì loại cuối. O(1). Dùng thư viện đã kiểm chứng (Caffeine/`moka`/`hashicorp/golang-lru`) trong sản phẩm; Caffeine/moka dùng TinyLFU cho tỉ lệ trúng cao hơn. Luôn có giới hạn kích thước + TTL.

## 4. Sắp xếp topo (Kahn)
```
indeg[v] = số cạnh vào; queue = các v có indeg=0
order = []
while queue: v = pop; order += v; for w in adj[v]: if --indeg[w]==0: push w
if len(order) < |V|: có chu trình → trả lỗi liệt kê các đỉnh còn lại
```
Dùng cho thứ tự phụ thuộc bước workflow, thứ tự migration, thứ tự build remote. Trả `Result` (chu trình là lỗi dự đoán được, không ném exception).

## 5. Sliding window counter (Redis)
```
key = rl:{subject}:{windowStart}
INCR current; EXPIRE 2*window
count = current + prev * (1 - elapsedFraction)   # xấp xỉ cửa sổ trượt, O(1), ít bộ nhớ
allow if count <= limit
```
Chấp nhận sai số nhỏ để đổi lấy O(1) và không lưu từng request.

## 6. Diff hai danh sách theo khoá
```
A, B → map theo khoá
toCreate = B \ A, toDelete = A \ B, toUpdate = {k ∈ A∩B | hash(A[k]) ≠ hash(B[k])}
```
Áp dụng đồng bộ dữ liệu, so sánh cấu hình, phát hiện thay đổi khi import; xử lý theo lô.

## 7. Chọn cấu trúc theo khối lượng
| Quy mô | Gợi ý |
|---|---|
| ≤ vài nghìn phần tử | Mảng + tìm tuyến tính vẫn ổn; ưu tiên dễ đọc |
| vài chục nghìn – triệu, tra cứu nhiều | Map/Set, chỉ mục theo khoá |
| Lớn hơn RAM | Đẩy xuống DB/engine (SQL, index), hoặc streaming + external sort |
| Dữ liệu xấp xỉ chấp nhận được | Bloom filter, HyperLogLog (đếm khác biệt), Count-Min (tần suất) |
Luôn đo với dữ liệu thực tế (hoặc sát thực) trước khi chọn; ghi lại giả định kích thước trong comment/ADR.

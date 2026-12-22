# 标准库集合

使用 `import std;` 时可直接写 `std::Vec<T>`、`std::HashMap<K,V>` 等名称。也可以单独 `import std::collection;`。如果需要调用 `Option.unwrap()`，再显式导入 `std::utils`。构造函数接受显式元素类型，例如 `std::collection::VecDeque<i32>::new()`。

| 类型 | 操作 | 元素约束与行为 |
| --- | --- | --- |
| `Vec<T>` | `new`、`from_iter`、`push`、`get`、`at`、`iter`、`iter_mut` | 连续存放数据，按下标访问。访问可能越界时优先使用返回 Option 的 `get`。 |
| `HashMap<K,V>` | `new`、`from_iter`、`insert`、`contains_key`、`get`、`get_mut`、`remove`、`iter` | 键满足 `Hashable`，重复插入替换原值。`from_iter` 接受二元 Tuple。 |
| `VecDeque<T>` | `new`、`new_with_cap`、`len`、`is_empty`、`get`、`front`、`back`、`push_front`、`push_back`、`pop_front`、`pop_back` | 环形缓冲区。按下标访问为 O(1)，两端插入均摊为 O(1)，两端弹出为 O(1)。 |
| `HashSet<T>` | `new`、`new_with_cap`、`len`、`is_empty`、`contains`、`insert`、`remove` | 元素需满足 `Hashable`。相等元素必须具有相同的哈希值。`insert` 和 `remove` 返回集合是否发生变化。 |
| `BinaryHeap<T>` | `new`、`len`、`is_empty`、`peek`、`push`、`pop` | 元素需满足 `Comparable`。最大堆，`peek` 和 `pop` 访问最大元素。允许重复元素。 |
| `LinkedList<T>` | `new`、`len`、`is_empty`、`front`、`back`、`push_front`、`push_back`、`pop_front`、`pop_back` | 单向链表，在连续缓冲区中存放数据和节点索引。两端插入均摊为 O(1)，`pop_front` 为 O(1)，`pop_back` 为 O(n)。删除后的槽位可供后续插入复用。 |

顺序容器的 `get`、`front`、`back` 和堆的 `peek` 返回 `Option<$T>`，越界或集合为空时返回 `None`。`pop`、`pop_front` 和 `pop_back` 返回拥有元素的 `Option<T>`。

`HashMap<K,V>::remove(key)` 返回被移除值的 `Option<V>`，`HashMap<K,V>::iter()` 提供对键值对 `Pair<K,V>` 的只读访问。

这些集合的 `iter()` 返回只读迭代器。可以通过 `next()` 拉取下一个引用或接入[惰性管道](language.md#惰性管道)，也可以把迭代器传给[反射展示](reflect.md)。迭代器指向首项，使用 `has_next()` 判断当前项是否存在，使用 `get_ref()` 读取引用，并用 `to_next()` 前进。双端队列和链表按头到尾遍历。堆按内部层序遍历。哈希集合和哈希映射的迭代顺序没有保证。

```mml
import std::collection;

func main() -> i32 {
    var queue = std::collection::VecDeque<i32>::new();
    queue.push_back(20);
    queue.push_front(10);

    var iter = queue.iter();
    var sum:i32 = 0;
    while iter.has_next() {
        sum += $iter.get_ref();
        iter.to_next();
    }
    return sum - 30;
}
```

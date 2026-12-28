# 反射展示

`std::reflect` 提供两种入口。类型绑定宏为具名类型生成接口。普通函数接受只读迭代器，适用于容器和自定义序列。需要读写 Driver 的声明数据时，使用[Driver 反射对象](macros.md)所在的 `std::reflection`。

## Unit 和 Enum

这四个反射宏都声明了共享借用接收者 `$self`。绑定左侧也必须写 `$self`。调用时直接写 `task.format()`，传入对象的共享借用。

```mml standalone
import std;
import std::reflect;

export enum Mode(i32) { Start(1), Done(9) };
impl Mode {
    api func format($self) -> std::String = std::reflect::format_enum!<Mode>();
    api func dump($self) = std::reflect::dump_enum!<Mode>();
}

export unit Task { pub mode:Mode; }
impl Task {
    api func format($self) -> std::String = std::reflect::format!<Task>();
}

func main() -> i32 {
    std::println!("{}", Mode::Done);
    val task = Task{Mode::Start};
    std::println!("{}", task);
    return 0;
}
```

- `format!<T>()` 和 `dump!<T>()` 按声明顺序访问 Unit 字段，各字段需要支持显示。前者返回拥有文本的 `String`，后者直接输出，不追加换行。
- `format_enum!<T>()` 和 `dump_enum!<T>()` 展示类型名和底层值。上例第一行是 `Mode(9)`。底层类型需要支持显示。当前枚举反射提供类型和字面量，无法直接取出声明中的成员名。
- 生成的 `format` 可以继续用于 `std::println!`、容器元素和外层结构。只需要打印时可以单独生成 `dump`。

## 按引用展示容器

```mml standalone
import std;
import std::reflect;

func main() -> i32 {
    var items = std::Vec<i32>::new();
    items.push(7);
    items.push(42);
    val text = std::reflect::format_items(items.iter());
    std::println!("{}", text.view());

    var table = std::HashMap<i32,i32>::new();
    table.insert(5, 6);
    std::reflect::dump_items(table.iter());
    return 0;
}
```

输出为 `[7, 42]` 和 `[5: 6]`。空容器显示 `[]`。哈希表和哈希集合不保证顺序。

`std::reflect::ItemIter<T>` 是 `IterRef<T>` 的别名。自定义迭代器需要提供 `has_next($self)`、`get_ref('$self) -> '$T` 和 `to_next($mut self)`。元素 `T` 必须满足 `Display`。两个函数消耗传入的迭代器，按共享引用读取剩余元素，容器保留所有权。

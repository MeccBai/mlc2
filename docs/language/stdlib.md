# 标准库指南

先按需要导入模块。导入 `std` 可以使用常用类型和输出宏。要使用文件、线程同步、管道或反射，请再显式导入对应模块。模块路径中的目录仅用于定位文件，具体可见性由导入和转导出决定。

| 任务 | 导入 | 入口 |
| --- | --- | --- |
| 保存文本或借用文本 | `std` | [String 与 str](str.md) |
| 处理可缺失的值和失败 | `std` | `Option<T>`、`Result<T,E>`、`Failure<E>`、[匹配与传播](language.md#错误传播与后缀-) |
| 存储元素 | `std` 或 `std::collection` | [Vec、HashMap、VecDeque、HashSet、BinaryHeap、LinkedList](collections-extra.md) |
| 按需处理序列 | `std::pipe` | [适配器和终端操作](language.md#惰性管道) |
| 生成文本和输出 | `std` | [format!、print!、println!、eprint!、eprintln!](formatting.md) |
| 展示结构、枚举和容器 | `std::reflect` | [反射展示](reflect.md) |
| 访问文件系统 | `std::fs` | [File、目录与路径](fs.md) |
| 共享所有权 | `std` | `Rc<T>`、`Arc<T>` 和读写守卫 |
| 跨线程协调 | `std::sync` | [RwLock、Once、Channel、Barrier](sync.md) |
| 使用编译期类型信息 | `std::meta` | [参数包、类型序列与反射](macros.md) |

## 从数据源到结果

下面把两个范围串起来，对每个值求平方，再取前三项。只有调用 `Vec::from_iter` 时才开始拉取元素。最后一行借用容器，打印 `[1, 4, 9]`。

```mml standalone
import std;
import std::pipe;
import std::reflect;
using _ = {std::pipe::chain, std::pipe::map, std::pipe::first};

func main() -> i32 {
    val square = (x:u64) -> u64 { return x * x; };
    val values = std::range(1, 3)
        | chain(std::range(3, 100))
        | map(square)
        | first(3)
        | std::Vec::from_iter;
    std::reflect::dump_items(values.iter());
    return 0;
}
```

要保留所有权，优先把 `items.iter()` 交给操作。迭代器产出引用时，收集后的容器也可能保存引用，原容器必须保持有效。需要保留原容器时，数字可以用 `map` 解引用。若可以消费原容器，则使用 `items.iter_val()` 按值移出元素，包括持有资源的值。要得到单个结果，可以直接调用 `fold` 或 `find`。

## 选择所有权与访问方式

- 单个所有者使用普通值。需要清理句柄时，参见[资源与借用](language.md#借用与生命周期)。
- 同线程共享可用 `Rc`，跨线程共享可用 `Arc`。用 `try_get()` 或 `try_get_mut()` 处理读写冲突，直接调用 `get()` 或 `get_mut()` 遇到冲突会中止。访问持续到守卫释放。
- 需要等待访问权时，使用 `std::Mutex` 或 `std::sync::RwLock`。只在临界区保留守卫。进入阻塞操作前确认其他线程不会依赖这把锁。
- 动态分配、文件系统和系统线程均依赖目标环境。无标准库目标请先阅读[嵌入式指南](embedded.md)。

## 自定义类型如何接入

提供公开的 `format($self) -> std::String` 可接入普通显示，提供 `next($mut self) -> std::Option<T>` 可接入惰性管道。自定义类型和标准库类型使用相同的可见性、泛型约束及借用规则。涉及原子访问、类型查询等语言原语时，按[内建能力说明](builtins.md)导入相应模块。

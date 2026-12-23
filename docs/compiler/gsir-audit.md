# GSIR 标准库定义期检查审计

范围为仓库内的 std 0.5.3，Windows x86_64 MSVC，Debug。这里关注未实例化模板能否提前发现错误。标准库使用新约束语法、模板进入 GSIR、定义期证明所有操作是三个不同问题。

## 标准库实测

在独立副本执行 `mlc setup --debug --triplet x86_64-pc-windows-msvc`，完成 12 项声明准备和 37 项源码构建。临时记录 [定义期入口](../../crates/semantic/src/ast/gsir/verify.rs) 和检查器的访问事件。多个构建会重复分析依赖，因此每个源文件和定义起止偏移的组合只统计首次访问。以下为单次快照，计数器未编入正式工具链。

| 观察项 | 结果 | 解释 |
| --- | ---: | --- |
| 模板定义位置 | 279 | 分布在 21 个文件中，278 个进入 GSIR，1 个在 fmt.mml 保留宏语法体 |
| Operation 访问 | 667 | 142 次声明、267 次返回、97 次求值、161 次 Lower。不含独立的分支和循环指令 |
| Operand::Resolve | 486 | 这些表达式仍交给定义期检查器，不能当成漏检数 |
| 表达式访问 | 3185 | 2421 次得到非空类型，761 次返回 None，3 次返回空类型。包含无返回值的调用及嵌套访问 |
| 成员调用 | 190 | 169 次取得接收者类型，21 次缺失，涉及 11 个模板位置。此项仅统计成员调用表达式 |

取得接收者类型不保证签名检查完整。缺失类型也不代表源程序有错误。为排除统计误判，下面用独立副本做反例测试。

## 可复现的差异

把下面的程序保存为单文件，用 `mlc ll` 检查。空的 `main` 保证没有调用 `probe`。

```mml
import std::utils;
import std::collection::iter;

func<I:std::collection::iter::Lazy<T>, T> probe(var source:I) -> std::utils::Option<T> {
    val x = source.next()?;
    x.not_present();
    return x;
}

func main() -> i32 { return 0; }
```

| 改动 | 实测结果 |
| --- | --- |
| 保持原样 | 通过，漏掉了未声明的能力 |
| 将声明改为 `val x:T = source.next()?;` | 定义期报错，要求 T 的所有能力分支提供该方法 |
| 改为 `match`，在 `T` 分支调用该方法 | 定义期报同类错误 |
| 给 `source.next()` 的中间值标注 `Option<T>`，再用 `?` 解包 | 仍然通过 |
| 在 main 中用 `RangeIter` 和 `u64` 实例化原模板 | 实例化时报 `Unknown interface` |

在 [terminal.mml](../../packages/std/0.5.3/source/std/pipe/terminal.mml) 的独立副本中也能复现。给 `find` 的 `item` 添加同样的错误调用会通过，显式标注 `item:T` 后被拒绝。在 `any` 的 `T` 分支插入同样的调用会直接被拒绝。原库没有添加这些错误调用。

探针中 `source.next()` 得到了类型。[表达式检查器](../../crates/gsir/src/verify/expression.rs) 对 `ConditionalReturn` 访问操作数后返回 `None`。接下来接收者类型缺失，方法调用无法进入能力检查。标准库记录到 11 处 `next()?` 没有得到结果类型，其中管道 9 处、HashSet 2 处。这些表达式和上表的成员调用属于不同统计口径，不能相加。

## 泛型容器和守卫

将对应文件复制为独立模块，追加空的 main，分别对原版和替换版运行 `mlc ll`。下列四组原版和替换版均通过，替换处的接收者均无可用类型。

| 标准库位置 | 原调用 | 替换调用 |
| --- | --- | --- |
| [Vec::from_iter](../../packages/std/0.5.3/source/std/collection/vec.mml#L30) | `result.push(item)` | `result.not_present(item)` |
| [HashMap::from_iter](../../packages/std/0.5.3/source/std/collection/hash_map.mml#L94) | `result.insert(item._0, item._1)` | `result.not_present(item._0, item._1)` |
| [BinaryHeap](../../packages/std/0.5.3/source/std/collection/binary_heap.mml#L27) | `get(index).unwrap()` | `get(index).not_present()` |
| [Channel](../../packages/std/0.5.3/source/std/sync/channel.mml#L25) | `guard.get_mut()` | `guard.not_present()` |

对 Vec 显式写出 `var result:Vec<T> = Vec<T>::new();` 仍然漏报。这与显式写出 `item:T` 可以恢复检查的情况不同。

## 建议顺序

1. 先补传播操作成功分支的类型推导，用同一约束下的 `match` 作对照。
2. 检查泛型类型应用、构造函数和方法返回类型的替换。以显式标注的 Vec 为起点，再验证守卫和链式调用。保持统一的符号解析和能力查询。
3. 对剩余接收者缺失的案例逐项复测。另查信息已知但方法不存在的诊断，以及无返回值和待特化结果的区分。
4. 最后评估结构化 `Lower` 和 `Resolve` 的收益。单纯删掉这两个枚举分支不能保证上述反例得到诊断。

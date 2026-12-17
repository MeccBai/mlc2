# 借用分析与任务解锁

[EIR 检查入口](../../crates/builder/src/eir.rs)在优化前调用 [securer](../../crates/securer/src/lib.rs)。函数的常量数组下标、移动、引用返回和借用检查不接收运行期保护配置。普通编译和 CTFE 共用这条路径。LSP 调用相同的静态检查入口。

## 来源与活跃区间

[前向分析](../../crates/securer/src/moves/borrow.rs)用 `Place` 表示绑定及其字段、下标和解引用路径。状态记录各位置可能持有的借用来源。覆盖某个引用会改变该位置的来源，其他副本仍保留原来的来源。分支汇合要保留所有可能到达的来源，循环还要考虑回边。

引用的来源决定它最晚何时有效。[反向分析](../../crates/securer/src/moves/borrow/live.rs)根据后续使用判断某次访问发生时哪些借用仍然活跃。检查访问冲突时比较位置是否重叠，因此读取一个字段不必阻止写入另一个独立字段。

跨函数分析用 `return_sources` 汇总可能为结果提供引用的输入。在调用点将这些输入映射回实参来源。例如，只返回第一个参数的函数保留第一个实参的借用。若两个返回分支分别返回两个参数，结果须保留两者的可能来源。返回来源分析只生成摘要，不能代替对函数体的完整检查。

## 任务的控制流合并

[任务检查](../../crates/securer/src/moves/borrow/contracts.rs)识别返回或构造 `#[async]#` 类型的操作。`Obligations` 按局部绑定记录待解锁状态。合并分支时，只要有一条路径仍待解锁，就保留该项。只有每条路径都待解锁，才允许调用解锁方法。

| 到达当前位置的路径 | 调用解锁方法 | 转移或离开作用域 |
| --- | --- | --- |
| 全部待解锁 | 允许一次 | 拒绝 |
| 部分待解锁 | 拒绝，可能重复解锁 | 拒绝，可能遗漏解锁 |
| 全部已解锁 | 拒绝 | 继续检查普通移动和借用规则 |

解锁接收者须能追溯到唯一的任务绑定，不能是其字段或下标。检查依据是属性和接收者来源，方法名没有特殊含义。任务解锁解除任务持有的借用，返回值自身携带的借用仍按来源继续追踪。

## LLVM 内存访问约定

- [参数映射](../../crates/codegen/src/func.rs)给直接传递的非拥有型可变引用加 [`noalias`](https://llvm.org/docs/LangRef.html#parameter-attributes)。`mut self` 使用同一映射。共享引用、资源所有者以及直接指向 `#[atomic]#` 类型的引用不加该标记。外部 FFI 和间接调用点不推断此约定。`unsafe` 代码仍须保证独占访问。
- [地址计算](../../crates/codegen/src/expr/linear/projection.rs)对已验证的常量数组下标和插入边界检查的动态下标使用 `inbounds`。未经检查的动态下标和裸指针偏移保留普通 GEP。
- [全局存储](../../crates/codegen/src/globals.rs)将 `global const` 定义为 LLVM `constant`。`global val` 仍使用 `global`。短期共享借用不足以证明内存在整个有效期内不变，因此普通读取不统一添加 `!invariant.load`。

回归测试覆盖[引用来源与访问冲突](../../crates/securer/src/tests.rs)、[任务解锁路径](../../tests/threads.rs)和[独占参数与运行期保护](../../src/driver/frontend/eir_tests.rs)。

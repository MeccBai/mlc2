# GSIR 标准库定义期检查审计

范围为仓库内的 std 0.5.3，Windows x86_64 MSVC，Debug。这里关注未实例化模板能否提前发现错误。标准库使用新约束语法、模板进入 GSIR、定义期证明所有操作是三个不同问题。

## P13 与 P14 证明结果和延迟检查

[ProofResult](../../crates/gsir/src/verify/decision.rs) 区分已证明、已拒绝和带原因的延迟。赋值、Union 成员、结构类型、能力实参和 Call 签名使用同一套结果。组合条件只要有一项确定冲突就拒绝。延迟不产生新的能力事实，实例化仍走普通语义检查。表达式的可选类型继续表达是否取得类型，缺少上下文目标本身不构成一项赋值义务。

[位置对齐](../../crates/gsir/src/verify/positions.rs) 同时用于参数列表和聚合字段。展开长度未知时，保留固定前缀、后缀及最少元素数。当固定项已占满目标，所有展开都只能为空，可以继续检查中间项。若省略或显式提供 env 都可行，尾部位置不唯一，不能强行对齐。数组对每个固定元素检查同一个元素类型。

局部别名按展开后的[类型结构](../../crates/gsir/src/aliases.rs)合并，忽略源码位置。引用的投影和投影的引用即使打印相同也不能合并。[诊断格式化](../../crates/semantic/src/ast/gsir/verify/display.rs)按声明重建嵌套类型名，符号身份保持独立。

调试版编译器在设置环境变量 `MLC_GSIR_AUDIT` 后向标准错误输出延迟原因、文件和源码范围。复查时用新包目录执行 setup，按这三项去重，避免重复统计被不同模块引用的声明。记录的是检查点，同一表达式可涉及多种义务。该统计不包括宏展开、ELIR 借用与析构等独立阶段。

本轮复测中，37 项标准库源码构建和 16 份正常对照通过，31 个错误变体均被拒绝。按上述口径得到 52 个延迟检查点。首次记录为 61 个，复用普通数值转换检查后，有 9 个位置不再需要等待常量求值。

| 原因 | 数量 | 仍需确认的内容 |
| --- | ---: | --- |
| ConstantValue | 23 | 原子操作的常量顺序，以及只有拿到值才能判定的数值转换 |
| ResourceBinding | 13 | 结合原始句柄、来源和资源策略验证绑定 |
| Specialization | 8 | 容器分配的元素类型、管道适配器约束和动态字段调用 |
| PackWidth | 7 | Group 和 Lambda 的展开宽度 |
| OperandType | 1 | thread 中 `function_get<T,R>(run_worker)` 交给 `get_addr` 的实参类型。返回值仍按目标指针宽度检查 |
| Projection | 0 | 本轮标准库没有单独因关联类型或可调用返回值投影而延迟的位置 |

这些数字是当前样本中已接入证明结果和延迟记录的检查点数量，不能据此推断所有语义路径均已覆盖。

## P12 局部类型别名、类型包投影和静态展开

在迁移后的 `std::pipe` 上复测，16 个正常对照（含实际调用 `group!`）通过，P8 的 27 个反例和额外 4 个错误变体均在定义期被拒。隔离目录的 Debug setup 完成 12 项声明准备和 37 项源码构建。

- [局部别名](../../crates/gsir/src/aliases.rs)在声明登记时按顺序展开。后续方法、等式和能力调用共用展开后的类型。`&&` 沿用左侧环境，`||` 对独立环境取相同绑定的交集。保留右侧类型给具体求解器检查，包括未使用的别名。
- [类型包](../../crates/gsir/src/solver.rs)通过 `all(P, Source)` 复用单元素约束的共同关联类型。求解器不把元素方法赋给包本身。实参绑定后再按位置检查每一项是否满足完整约束。
- [静态展开](../../crates/gsir/src/verify/expression.rs)在独立的控制流环境里检查表达式列表的展开体。固定函数名可以当场解析，动态字段名、展开数量和实际移动次数留到实例化。

原先单列的 pipe 三例都已覆盖。只改 `row` 或同时改掉所有 `Tuple<I::Item>`，保留 `Source` 要求的 `Item`，都会因缺少 `Absent` 的保证而报错。若连声明的契约也改成 `Absent`，则要在传入实际迭代器时检查。MutexRef 返回局部引用仍由 ELIR 拒绝。下文为各阶段的历史记录。

## P11 Tuple 字段、Union 成员和回调返回值

独立包目录下的 Debug setup 通过了 12 项声明准备和 37 项源码构建。15 份原始对照源码全部通过。P8 列出的 27 个反例全部在定义期被拒，其中本轮补齐 6 个。

| 位置 | 定义期检查 |
| --- | --- |
| [Tuple](../../crates/semantic/src/ast/gsir/tests/tuple.rs) | 已知长度时按位置检查字段数量和类型，复用聚合初始化的转换规则。拒绝用 bool 初始化 u64，以及把 `Tuple<A,B>` 的两项颠倒。 |
| [Union](../../crates/semantic/src/ast/gsir/tests/union.rs) | 显式构造和隐式注入都要求每个约束分支能精确匹配一层成员。检查覆盖 find 返回值、适配器字段赋值和 drain 返回值。 |
| [回调](../../crates/semantic/src/ast/gsir/tests/callback.rs) | 从调用签名取得结果类型，允许把 `return_of<F>` 传给其他约束。对结果调用方法时，每个分支都必须提供该方法。 |

下文单列的 4 个边界不计入这 27 项。未知宽度的类型包仍需实例化展开，局部引用逃逸仍由 ELIR 检查。

## P10 返回值、数值转换和结构类型兼容

复测 P8 的 8 个反例，全部在没有实例化调用的情况下被拒。P9 的 13 个反例也继续被拒，11 份原始对照源码全部通过。测试使用独立包目录，标准库 37 项源码构建通过。

| 检查 | 已提前的诊断 | 保留到实例化的部分 |
| --- | --- | --- |
| [返回语句](../../crates/gsir/src/verify/lower.rs) | 有返回值的函数不能写裸 `return;`，即使返回的是普通类型参数 T | 允许具体化为 void 的调用结果投影 |
| [数值转换](../../crates/semantic/src/ast/gsir/verify/numeric.rs) | 复用字面量初始化、显式 cast 和运行时转换。给 u64 返回 `cast<i32>(-1)` 越界，给 u8 返回 u64 字段需要显式转换 | 未折叠常量、无法确定常量性的调用，以及只有类型信息、缺少原始操作数的转换 |
| [结构类型](../../crates/semantic/src/ast/gsir/verify/structure.rs) | 复用普通类型兼容、单层 Union 成员选择和字符串字面量的 UTF-8 字节长度检查。不同 Unit 即使布局相同也不能互换 | 依赖类型参数的 Union 候选、资源接收的来源和策略、未确定的投影 |

数值检查保留操作数，区分常量槽位和运行时变量。显式转换后使用转换结果检查目标范围，例如 `cast<u8>(-1)` 的值为 255，可以赋给 u64。诊断在显示嵌套类型时还原当前声明的泛型参数名，不改变类型身份。回归测试见[返回值](../../crates/semantic/src/ast/gsir/verify/flow/tests.rs)、[数值](../../crates/semantic/src/ast/gsir/tests/numeric.rs)和[结构类型](../../crates/semantic/src/ast/gsir/tests/structure.rs)。

P8 清单中仍有 6 个待补的证明用例，涉及 Tuple 字段和泛型能力，另有 4 个阶段边界。下文保留各轮审计时的统计。

## P9 内建调用

P8 的 13 个内建调用反例均已提前到定义期诊断。下文 P8 数字保留为改动前的基线。其余 14 个类型检查反例和 4 个阶段边界不在这次修改范围内。

- [调用规划](../../crates/semantic/src/ast/gsir/verify/calls.rs) 和普通调用共用[内建识别](../../crates/builtin/src/lib.rs)。模块内建依据解析后的声明身份识别，别名沿用原声明，普通同名函数不获得内建身份。函数和方法从声明属性取得 unsafe 权限。
- [普通内建](../../crates/semantic/src/ast/gsir/verify/calls/ordinary.rs) 复用 [BuiltinPlanner](../../crates/expression/src/ast/linear/build/builtin.rs) 和 [invoke](../../crates/builtin/src/invoke.rs) 的类型规则。检查时传入操作数类型和可直接读取的常量，保留符号化的结果类型供后续表达式使用。显式资源局部变量按声明的资源策略继续推断。
- [原子调用](../../crates/semantic/src/ast/gsir/verify/calls/atomic.rs) 复用[接收者、存储和内存序规则](../../crates/builtin/src/invoke/atomic.rs)。例如 `load(self, Order::Release)` 在定义处即可拒绝。若内存序来自 const 泛型参数，则等绑定后再检查具体值。

定义期不生成 ELIR，也不执行模板。涉及未知类型包宽度、依赖具体布局的操作、尚未折叠的常量和虚表行选择时，实例化仍须校验。回归测试见[普通内建](../../crates/semantic/src/ast/gsir/tests/builtin.rs)与[原子操作](../../crates/semantic/src/ast/gsir/tests/atomic.rs)。

## P8 全库复查

原版通过 `mlc setup --debug --triplet x86_64-pc-windows-msvc -j 1`，完成 12 项声明准备和 37 项源码构建。对全部 21 个含模板的文件做了单点变异。89 个负例中，58 个在定义期被拒，31 个在显式使用后才报错。后者有 27 个值得补定义期验证，3 个涉及类型包展开，1 个属于借用检查。没有发现这 31 个错误绕过实例化。抽样针对易漏路径，比例不能外推到任意程序。

| 模块组 | 含模板文件 | 变异 | 定义期拒绝 | 使用后才拒绝 |
| --- | ---: | ---: | ---: | ---: |
| collection，除 iter | 6 | 30 | 25 | 5 |
| pipe、adapters、terminal、collection/iter | 4 | 18 | 9 | 9 |
| atomic、mutex、rc、thread、sync 下的泛型模块 | 7 | 28 | 18 | 10 |
| utils、fmt、fmt/plan、reflect/items | 4 | 13 | 6 | 7 |
| 合计 | 21 | 89 | 58 | 31 |

定义期拒绝只按编译结果计数，可能由其他检查先报错。例如把 terminal 中的 `@item` 改为 `item`，先报后续重复消费，单凭此例无法确认参数类型检查是否完整。正向对照包括无约束的 `value.absent()`、布尔下标、分支类型不一致、缺失 Send 约束和交换独立的回调参数，均已在定义期拒绝。

### 检查路径

在独立编译器副本中记录 [Definition::check](../../crates/semantic/src/ast/gsir/verify.rs) 和 [表达式检查](../../crates/gsir/src/verify/expression.rs)。按文件路径和定义起止位置去重，只统计每个定义第一次访问期间的事件。下表按访问次数统计，嵌套表达式会分别计数。

| 观测点 | 结果 | 解读 |
| --- | --- | --- |
| 模板位置 | 279 | 278 个 GSIR，fmt 中 1 个非 GSIR 语法体 |
| 表达式返回类型 | 3,159 次中 2,873 次非空，283 次 None，3 次空类型 | 3 次空类型均为 utils 中的 `std::meta::Args`。无返回值调用也可能得到 None |
| 方法接收者 | 190 / 190 有类型 | 仍须检查方法签名、参数与返回值 |
| 调用计划 | 417 次中 352 次有计划，65 次无计划 | 无计划包括 abort 29、is_debug 4、source_location 2、mem 24、atomic 6 |

有计划也可能缺少结果类型。[调用规划](../../crates/semantic/src/ast/gsir/verify/calls.rs) 对 `str::len` 可以给出 `Value(None)`，后续就无法从返回值证明方法是否存在。反过来，29 次 abort 无计划也不能算成 29 个错误。

### 建议补齐的 27 个反例

以下位置相对 `packages/std/0.5.3/source/std/`。同一行的多个改动分别测试。每例都在原版可用的具体调用下验证过失败。

| 优先顺序 | 数量 | 变异与触发条件 |
| --- | ---: | --- |
| 内建调用 | 13 | atomic:31 的 load 少参、布尔顺序、Release、整数目标、结果调用不存在的方法，:38 的 store 用 Acquire，:66 的 compare_exchange 失败序用 Release。rc:63–65 去掉 unsafe 或给 unsafe_create 多传 1。collection/linked_list:23 对 null_alloc 结果调 bad。utils:242 和 fmt/plan:13 对 str::len 结果调 absent，另测 str::len(true) |
| 返回值缺失 | 2 | utils:242 的 Option.unwrap 和 fmt:69 的 current_kind 改成裸 `return;`。后者明确返回 u8 |
| 数值兼容 | 2 | collection/vec:70 给 u64 返回 `cast<i32>(-1)`，fmt:69 给 u8 返回 u64 字段 argument_index |
| 结构类型不匹配 | 4 | collection/hash_map:113 给 u64 返回 entries，binary_heap:12 用 false 初始化 VecDeque 字段，hash_set:15 返回 HashMap，reflect/items:18 给 String 返回 true |
| Tuple 字段 | 2 | pipe/adapters:24 将首个 u64 字段换为 true，pipe:186 将 `Tuple<A,B>{a,b}` 的值互换，用不同的 A、B 验证 |
| 泛型能力证明 | 4 | pipe:41 对回调结果调 absent，pipe/terminal:10、pipe/adapters:78、collection/iter:158 将 Option 的返回值或赋值改为 bool。后面三例需证明所有允许的 T 都能接收 bool，仅在 T 为 bool 时成立不足以通过通用检查 |

建议先复用内建签名、常量参数规则及结果推断，再补 [Return](../../crates/gsir/src/verify/lower.rs) 的空返回分支和[类型兼容](../../crates/gsir/src/verify/types.rs)。当前基础类型比较主要区分布尔和数值，[结构比较](../../crates/semantic/src/ast/gsir/verify.rs) 对部分异类组合放行。应区分已知冲突、已证明兼容、仍待实例化三种情况，保留合法整数提升、单层 Union 注入和 FFI 资源接收。

### 单列的 4 个边界与诊断问题

- pipe:151、153、157 分别将 `I::Item` 换成 `I::Absent`、将 static for 中的 pull 换成 absent、给 row 增加 absent 调用。类型包长度和成员可能依赖实例。可先独立检查固定名称，避免把整段展开都当作已证明。
- mutex:140 返回局部副本的地址，由实例化后的 ELIR 借用检查拒绝。保留该检查分工。
- 另有三组诊断显示原始 NUL 字符和 `generic:ArenaIndex(FileId(...), ...)`，涉及 HashSet、terminal 的 match 分支和可变引用。建议递归格式化引用内部的泛型名。此项不重复计入漏检。

### 最小复查步骤

用隔离的 MLC 根目录复制仓库 packages 并运行上面的 setup。复制待测模块为独立文件，追加空 main，用 `mlc ll --debug -o ll probe.mml` 检查。然后替换成实际调用，先确认原版两种 main 都通过，再单独修改模板并重复两次。举例，在 utils.mml 副本的 Option.unwrap 中将 `return value;` 改为 `return;`，空 main 通过，下面的调用报缺少返回值。

```mml
func main() -> i32 {
    val a: Option<i32> = 2;
    return a.unwrap();
}
```

const func 要从另一模块的常量上下文调用。将 fmt/plan.mml 复制为 plan.mml，在相邻文件中使用 `import plan;` 和 `const v = plan::scan_format<1,1>("{}");`。同模块调用或运行时调用自身就会失败，不能作为对照。

## P4 和 P5 的定义期回归

以下测试不需要调用被检查的泛型函数。正例和反例共同验证哪些结论在定义处就能得到。

| 检查入口 | 定义期验证内容 |
| --- | --- |
| [聚合](../../crates/semantic/src/ast/gsir/tests/aggregate.rs) | 数组元素、嵌套字段、Unit 实参约束、Union 成员以及聚合中的移动次数 |
| [调用](../../crates/semantic/src/ast/gsir/tests/calls.rs) | 返回位置和形参向内传递类型、保证方法反推、实参优先 |
| [能力](../../crates/semantic/src/ast/gsir/tests/proof.rs) | 字段与方法可见性、调用、重载、整数下标以及析取约束的共同保证 |
| [控制流](../../crates/semantic/src/ast/gsir/verify/flow/tests.rs) | 值分支、移动、函数地址、嵌套类型与传播运算符 |

对于 `?`，定义期会代入成功与失败类型。两个失败类型已经具体时，直接复用实例化的精确匹配规则。遇到抽象类型时，只拒绝已能证明的不兼容关系。提前返回、移动和清理仍由实例化后的控制流处理。

下文的统计是历史快照。缺少静态展开宽度、宏结果或实际类型绑定时，检查会延后，不能把未知类型当成证明成功。

## 语句结构化后的边界

以下计数记录的是语句结构化之前的两轮审计。后续已移除 `Operation::Lower`。原先通过它转交的普通语句由 [GSIR 绑定器](../../crates/gsir/src/bind.rs) 显式分类，并递归绑定子块。P2 已移除 `Operand::Resolve`，[符号表达式](../../crates/gsir/src/expression.rs) 递归表示值分支、调用、聚合和静态展开。P3 已删除整树转换，普通表达式和泛型实例共用[逐节点推断入口](../../crates/expression/src/lib.rs)。这些改动不代表定义期所有类型都已知。结构化后的操作数量与下表不能直接比较。

## P4 之前的类型传播复测

同一标准库、同一目标下，12 项声明准备和 37 项源码构建均成功。按下文的去重规则复测，模板位置仍为 279 个，GSIR 仍有 161 次 `Lower` 和 486 次 `Resolve`。本次变化集中在定义期类型传播。

| 指标 | 修复前 | 修复后 |
| --- | ---: | ---: |
| 取得接收者类型的成员调用 | 169 / 190 | 190 / 190 |
| 取得成功分支类型的 `next()?` | 0 / 11 | 11 / 11 |
| 取得非空类型的表达式 | 2421 / 3185 | 2839 / 3185 |
| 表达式返回 `None` | 761 | 343 |
| 表达式返回空类型 | 3 | 3 |

修复后，下面的 `probe` 和 `find` 反例在未实例化时就报告缺少方法能力。四组容器和守卫的原版通过，替换版均报告 `Unknown interface`，显式标注 `Vec<T>` 的替换版也被拒绝。

- [传播检查](../../crates/semantic/src/ast/gsir/verify/flow.rs) 从可传播声明取得成功类型，并按实际类型参数替换。该轮复测时，失败分支兼容性和提前返回的控制流由特化后的语义处理负责。
- [调用检查](../../crates/semantic/src/ast/gsir/verify/calls.rs) 复用实参推断与类型替换，保留嵌套返回值的类型关系。缺少必要绑定时仍允许延迟。
- [成员和运算符检查](../../crates/semantic/src/ast/gsir/verify/expression.rs) 复用索引投影和运算符目标查询，沿字段、索引和解引用继续传递类型。

这组数据只衡量标准库样本中能否取得类型。无返回值调用也可能返回 `None`，不能据此推算剩余错误数量或断言所有泛型都完成了定义期检查。

## 修复前基线

在独立副本执行 `mlc setup --debug --triplet x86_64-pc-windows-msvc`，完成 12 项声明准备和 37 项源码构建。临时记录 [定义期入口](../../crates/semantic/src/ast/gsir/verify.rs) 和检查器的访问事件。多个构建会重复分析依赖，因此每个源文件和定义起止偏移的组合只统计首次访问。以下为单次快照，计数器未编入正式工具链。

| 观察项 | 结果 | 解释 |
| --- | ---: | --- |
| 模板定义位置 | 279 | 分布在 21 个文件中，278 个进入 GSIR，1 个在 fmt.mml 保留宏语法体 |
| Operation 访问 | 667 | 142 次声明、267 次返回、97 次求值、161 次 Lower。不含独立的分支和循环指令 |
| Operand::Resolve | 486 | 这些表达式仍交给定义期检查器，不能当成漏检数 |
| 表达式访问 | 3185 | 2421 次得到非空类型，761 次返回 None，3 次返回空类型。包含无返回值的调用及嵌套访问 |
| 成员调用 | 190 | 169 次取得接收者类型，21 次缺失，涉及 11 个模板位置。此项仅统计成员调用表达式 |

取得接收者类型不保证签名检查完整。缺失类型也不代表源程序有错误。为排除统计误判，下面用独立副本做反例测试。

## 修复前的对照用例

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

## 修复前的泛型容器和守卫

将对应文件复制为独立模块，追加空的 main，分别对原版和替换版运行 `mlc ll`。下列四组原版和替换版均通过，替换处的接收者均无可用类型。

| 标准库位置 | 原调用 | 替换调用 |
| --- | --- | --- |
| [Vec::from_iter](../../packages/std/0.5.3/source/std/collection/vec.mml#L30) | `result.push(item)` | `result.not_present(item)` |
| [HashMap::from_iter](../../packages/std/0.5.3/source/std/collection/hash_map.mml#L94) | `result.insert(item._0, item._1)` | `result.not_present(item._0, item._1)` |
| [BinaryHeap](../../packages/std/0.5.3/source/std/collection/binary_heap.mml#L27) | `get(index).unwrap()` | `get(index).not_present()` |
| [Channel](../../packages/std/0.5.3/source/std/sync/channel.mml#L25) | `guard.get_mut()` | `guard.not_present()` |

对 Vec 显式写出 `var result:Vec<T> = Vec<T>::new();` 仍然漏报。这与显式写出 `item:T` 可以恢复检查的情况不同。

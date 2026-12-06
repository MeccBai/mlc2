# EIR 迁移交接

目标是让前端从 `TempExpr` 直接生成带类型的 EIR，再删除旧 `Expression`、`CompAtom` 和旧 lowering。函数持有连续的指令流，语句内的表达式通过范围引用指令及其结果。结构化控制流继续由语句层持有。

## 当前边界

- [EIR 构建入口](../crates/core/src/ast/linear/build.rs) 已处理字面量、变量、枚举值、括号、一元和二元运算、成员、下标、聚合及部分调用。表达式语句、条件、赋值左侧和普通 `match` 已接入。分支常量通过 `ConstantValue::materialize` 取得。
- [调用构建](../crates/core/src/ast/linear/build/call.rs) 已处理从 EIR 入口进入的普通直接调用和函数指针调用。仍从旧表达式入口进入的调用会沿旧路径解析，即使其目标是普通函数。
- [变量声明](../crates/core/src/ast/statement/variable.rs) 已接入显式和推断类型的数组字面量。显式数组保持超长报错、缺项补零和警告，含函数指针的元素仍要求完整初始化。

## 剩余工作

| 顺序 | 工作 | 入口及验收 |
| --- | --- | --- |
| 1 | 接完调用 | 迁移 [旧调用解析](../crates/core/src/ast/expression/creator/calls.rs) 里的成员和关联调用、显式和推断泛型、内建及 const 调用。复用符号查找、可见性检查和实例化。参数从 `TempExpr` 递归构建，保留接收者、参数数量和类型、可变参数、管道求值顺序、const 调用限制及 LSP 参数提示。确认嵌套调用仍按求值顺序进入连续指令流。 |
| 2 | 接完初始化 | 迁移 [变量声明](../crates/core/src/ast/statement/variable.rs) 的非数组分支，以及 [模块声明](../crates/core/src/ast/module/declarations.rs) 中仍解析旧表达式的常量或枚举入口。让声明类型作为初始化的目标类型输入，保留推断、字符串到字节数组、聚合字段检查、数值范围和精度诊断，以及资源的移动和借用。保留全局变量的初始化顺序和资源限制。 |
| 3 | 接入其他语句 | [赋值右侧](../crates/core/src/ast/statement/assignment.rs)、[返回值](../crates/core/src/ast/statement/exits.rs)、[迭代器](../crates/core/src/ast/statement/iterator.rs) 和 [语句构建](../crates/core/src/ast/statement/creator.rs) 仍有旧入口。目标类型检查可以复用第 2 项的入口，调用参数、初始化和赋值各自保留原有的隐式转换规则。返回值继续检查引用逃逸，迭代器保留合成调用、循环变量及其作用域。 |
| 4 | 接完宏和常量 | [构建入口](../crates/core/src/ast/linear/build.rs) 的宏分支仍经由 `Expression::new`。把展开后的表达式送回 EIR 构建，并迁移仍依赖旧节点的 meta 操作。移除 [常量求值](../crates/core/src/infer/constant_value.rs) 的 `Checked(Box<Expression>)` 之前，确认现有调用方都有替代路径。保留 `materialize` 作为可替换的求值接口，即时常量限制由这层表达。 |
| 5 | 删除旧实现 | 从编译入口移除 `resolve_checked`、`build::checked` 和 [旧 planner](../crates/core/src/ast/linear/planner.rs)。将依赖测试专用 `Variable::init_val` 的断言改为检查 EIR、源码范围和诊断，然后删除字段和旧表达式类型。运算符、字面量和优先级算法仍被 EIR 使用，删除旧模块前先迁出这些定义。 |

初始化和赋值仍应区分新建存储与写入已有位置。已有目标可能被右侧读取，必须等右侧求值完成再写入。只在能证明目标可直接接收结果时复用现有融合逻辑。用户输入错误由语义构建阶段提交带 span 的诊断，后端直接消费已检查的类型、可写性和资源转移信息。

## 验证

上一轮 `cargo check --workspace --all-targets` 通过，core 和 codegen 共通过 453 个单元测试，构建、常量求值、数值范围、函数指针、LSP 和资源共通过 61 个集成测试。继续迁移时按改动点补查 union、宏和隐式迭代器路径。

```powershell
cargo check --workspace --all-targets
cargo test -p mlc_core -p mlc_codegen --lib
cargo test --test build_pipeline --test constant_eval --test numeric_limits --test function_pointer --test lsp_cli --test resources -- --test-threads=1
rg -n 'Expression::new|resolve_checked|build::checked|Checked\(Box<Expression>|legacy_initializer' crates/core/src
```

删除验收以引用检查和编译结果为准。测试也应通过 EIR 入口覆盖调用参数、初始化元素及其 span，避免仅验证已经失去生产调用方的旧节点。

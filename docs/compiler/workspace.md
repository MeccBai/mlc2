# Workspace 分层

| Package | 位置 | 职责 |
| --- | --- | --- |
| `mlc_manifest` | `crates/manifest` | 公共常量、目录布局、目标架构、系统、默认 ABI、triplet 和 linker |
| `mlc_syntax` | `crates/syntax` | lexer、Chumsky parser、Temp AST、共享语法定义 |
| `mlc_builtin` | `crates/builtin` | 内建模块注册、符号声明、调用与原子操作检查、动态分发表、操作权限与文档 |
| `mlc_type` | `crates/type` | 类型推断、类型应用、兼容性、标量转换与递归布局计算 |
| `mlc_gsir` | `crates/gsir` | 泛型体绑定与解释、约束验证、能力求解与实例证明、抽象作用域、移动分析 |
| `mlc_context` | `crates/context` | 前端共享模型、工作线程配置、类型解析、推断和 CTFE 适配、阶段间回调契约 |
| `mlc_statement` | `crates/statement` | 语句构造、局部绑定、赋值、分支与迭代、作用域退出和使用检查 |
| `mlc_expression` | `crates/expression` | 表达式构造与检查、类型传播、调用选择、操作数和常量求值规则、聚合与运算符检查 |
| `mlc_elir` | `crates/elir` | 线性函数体、表达式线性化、结构化遍历与调用图 |
| `mlc_symbols` | `crates/symbols` | [名称与接口查询、作用域切换](core_resolution.md)、别名展开、类型池、声明冻结、语句上下文及并行符号表 |
| `mlc_instance` | `crates/instance` | 实例身份、抢占与发布、并行任务调度、实例表合并 |
| `mlc_eval` | `crates/eval` | 常量数据、算术折叠与宿主求值执行器接口 |
| `mlc_semantic` | `crates/semantic` | 前端入口、模块与声明绑定、实例化、阶段组装和调度 |
| `mlc_core` | `crates/core` | 类型与索引、Unit 与资源策略、常量、属性、来源契约、函数和方法签名、虚表记录、绑定、表达式和语句数据模型 |
| `mlc_codegen` | `crates/codegen` | ELIR → LLVM IR、ABI 映射与生成诊断 |
| `mlc_diagnostic` | `crates/diagnostic` | 错误、警告与源位置报告 |
| `mlc_macros` | `crates/macros` | Syntax IR 展开、元信息和静态控制流 |
| `mlc_securer` | `crates/securer` | 移动、借用、生命周期与安全检查 |
| `mlc_interpreter` | `crates/interpreter` | 有预算限制的 ELIR 求值 |
| `mlc_optimizer` | `crates/optimizer` | ELIR 语句和局部值消除 |
| `mlc_ctfe` | `crates/ctfe` | 宿主原生常量求值及缓存 |
| `mlc_builder` | `crates/builder` | 公共前端管线、接口摘要、构建产物、路径管理、LLVM OBJ 输出和链接 |
| `mlc_examples` | `crates/examples` | 按主题组织的内嵌示例源码、索引与文本输出 |
| `mlc_formatter` | `crates/formatter` | 固定样式格式化、注释与 token 保真 |
| `ffi_parser` | `crates/ffi_parser` | 受限 C 头文件声明 → Temp AST |
| `mlc` | 根 package 的 `src` | mlc 参数路由、mlc-build 编译构建、mlc-fmt 格式化、mlc-example 示例浏览和 mlc-lsp 语言服务 |

生产依赖没有环。semantic、codegen、builder 和 ffi_parser 直接依赖 manifest。
下图的箭头由使用方指向直接依赖，省略与语义分析无关的依赖。

```text
mlc_semantic → mlc_statement / mlc_expression / mlc_context / mlc_core / mlc_type / mlc_symbols / mlc_instance / mlc_gsir
mlc_statement → mlc_expression / mlc_syntax / mlc_diagnostic
mlc_context → mlc_symbols / mlc_instance / mlc_gsir / mlc_elir / mlc_eval / mlc_type / mlc_builtin / mlc_core / mlc_syntax / mlc_diagnostic
mlc_eval → mlc_type / mlc_elir
mlc_type / mlc_instance / mlc_gsir / mlc_elir → mlc_core
mlc_symbols → mlc_core / mlc_syntax / mlc_diagnostic / mlc_instance / mlc_gsir
mlc_expression → mlc_context / mlc_symbols / mlc_manifest / mlc_diagnostic / mlc_elir / mlc_eval / mlc_type / mlc_builtin / mlc_core / mlc_syntax
mlc_builtin → mlc_core / mlc_syntax
mlc_core → mlc_syntax / mlc_diagnostic
```

[共享模型](../../crates/core/src/lib.rs) 保存类型、[函数签名](../../crates/core/src/signature.rs)、[变量绑定](../../crates/core/src/binding.rs) 和 [ELIR 指令与语句](../../crates/core/src/ir.rs)。函数体的构造和遍历由 mlc_elir 提供。构建入口决定并发度。[实例调度器](../../crates/instance/src/schedule.rs) 复用当前线程池，按输入顺序返回已提交的结果。[语义层](../../crates/semantic/src/ast/module/analysis/schedule.rs) 提供分析任务及 CTFE 执行环境。

[表达式分析器](../../crates/expression/src/lib.rs) 通过 `dyn Host` 请求具体语义操作。调用参数按源码顺序求值，空类型包的副作用保留在原位置。字段和下标的[投影检查](../../crates/expression/src/projection.rs)使用共享类型接口。语义层负责名称解析、触发实例化、记录编辑器信息和提交错误。

[调用选择](../../crates/expression/src/route.rs) 对普通路径只请求一次符号解析，由同一结果判断变量遮蔽、内建、方法和函数。只有可见的模板与期望类型匹配时，才使用该类型推断关联函数的所有者。[方法调用](../../crates/expression/src/interface.rs) 通过查询接口检查接收者、可见性和约束证据。宏参数在调用点的作用域查询。

语句直接调用表达式构造器。`if`、`match` 等表达式内部的语句块通过 [StatementLowering](../../crates/context/src/lib.rs) 回到语句层。[前端入口](../../crates/semantic/src/lib.rs) 为每份配置注入无状态的回调实现，表达式和实例化回调分别由 `ExpressionLowering` 和 `InstanceLowering` 描述。各阶段沿用调用方的符号表和作用域。

[操作数](../../crates/expression/src/operand.rs) 同时携带 ELIR 来源和可选的常量求值信息。[二元表达式](../../crates/expression/src/binary.rs) 复用类型推断和常量求值器。表达式层的[宿主](../../crates/expression/src/ast/linear/build/host.rs) 提供具体的类型注册、作用域和诊断上下文。

[内建调用](../../crates/builtin/src/invoke.rs) 检查参数、资源策略和返回类型，[原子操作](../../crates/builtin/src/invoke/atomic.rs) 检查内存序。[表达式降低](../../crates/expression/src/builtin.rs) 根据检查结果准备操作数，折叠可求值的常量并构造 ELIR。

[公共内建标识](../../crates/core/src/builtin.rs)供 IR 和内建模块共用。动态分发规则由 [mlc_builtin](../../crates/builtin/src/dispatch.rs) 提供，core 无需依赖内建模块注册表。

[推断器](../../crates/type/src/infer.rs) 通过查询接口读取类型。泛型匹配返回参数绑定或结构化错误。mlc_context 提供实际符号、补全约束证据、发起实例化并在源码位置提交诊断。类型应用只接受显式声明的资源策略。普通结构体即使因持有资源而需要析构，也仍可直接以类型名使用。

[类型查询](../../crates/core/src/model.rs) 只提供类型、模板和目标布局。需要调用签名或 unlock 属性的检查使用 [CallLookup](../../crates/context/src/ast/linear/lookup.rs)。`CompilerTypes` 定义在 `mlc_core`，语义层通过 `CompilerModel` 绑定具体函数体和实例化回调。

定义期由 GSIR [校验约束声明](../../crates/gsir/src/constraints.rs)，[能力求解器](../../crates/gsir/src/solver.rs) 区分所有分支都保证的能力和仅部分分支提供的能力。反向推断只能使用前者。

[GSIR 绑定器](../../crates/gsir/src/bind.rs) 在定义处为参数、声明、循环元素和 Union 分支绑定分配词法槽位。赋值和复合赋值共享一条带可选运算符的指令。`for`、两种 `match` 和环境作用域持有递归绑定的 `Block`。循环控制、返回和 `yield` 都有显式操作。新增语法语句时，绑定器必须明确选择对应操作或宏处理路径。

[定义期检查器](../../crates/gsir/src/verify/lower.rs) 和[实例化适配器](../../crates/semantic/src/ast/gsir/body.rs) 读取同一份语句结构。实例化时，[StatementBody](../../crates/statement/src/lib.rs) 让普通源码和 GSIR 复用作用域构造、类型检查及 ELIR 生成。语句构造器先建立子作用域并装入循环元素或分支变量，再解释子块。各 Union 分支的同名变量可以拥有不同类型，绑定只在当前分支有效。

宏来源的作用域和需要宏展开的语句由宏路径处理。[表达式绑定器](../../crates/gsir/src/bind/expression.rs) 递归绑定初始化器、赋值目标、模式和调用实参。局部读取记录词法槽位，外部名称保留路径。值分支使用同一套指令和子块，列表中的静态展开单独绑定循环变量。定义期检查直接遍历这些节点。类型标注仍由共享类型解析器处理。

[定义期类型传播](../../crates/gsir/src/verify/expression.rs) 从声明、赋值、返回位置和已知形参取得期望类型。值表达式单独保存结果类型，缺少上下文时由第一个能确定类型的产值分支提供。嵌套表达式结束后恢复外层期望。数组、Unit 字段和具名 Union 构造继续向内传递类型。只有一个候选匹配所写构造器时，Union 才提供该候选的期望类型。

[调用检查](../../crates/semantic/src/ast/gsir/verify/calls.rs) 先定位目标和签名，再访问实参，最后合并绑定并证明约束。实参的已知类型优先于返回位置的提示。能力反推、泛型聚合推断、数组初始化、成员和下标投影复用普通推断器及表达式构建器的规则。检查器不能为了获取一个类型重复消费实参，也不能凭借析取约束中某一个分支的能力通过检查。

[定义期与实例化的边界](gsir-audit.md) 取决于可用证据。未知长度的展开会使后续实参位置不确定。宏产生的值、仍未绑定的投影、依赖常量求值的签名和具体数值转换由后续阶段继续处理。

普通函数和泛型实例共用[表达式推断器](../../crates/expression/src/lib.rs)。[共享输入](../../crates/expression/src/input.rs) 逐节点取出 Syntax IR 的自有数据或借用 GSIR 的子节点。实例化期间不重建语法树。局部读取使用实例内的词法槽位，循环和 Union 分支绑定从当前作用域取得。值分支使用各自的语句入口，共享结果槽位、类型检查和控制流完整性检查。静态成员展开按槽位绑定字段名。

实例化时，[具体求值器](../../crates/gsir/src/evaluate.rs) 对实际类型验证原始约束。[证明环境](../../crates/gsir/src/proof.rs) 维护 Self、类型包和关联类型的绑定，合并分支时只保留一致的绑定。GSIR 负责[内建谓词](../../crates/gsir/src/predicate.rs)和[接口签名匹配](../../crates/gsir/src/interface.rs)，包括接收者与引用来源契约。

[语义层适配器](../../crates/context/src/ast/capability.rs) 提供定义模块的解析环境、可见方法和关联类型查询，负责具体实例化及诊断。GSIR 与 ELIR 彼此独立。mlc_expression 完成重载选择并向 [ELIR 线性化器](../../crates/elir/src/lower.rs) 提交已解析的操作数。

codegen 直接使用 mlc_type。interpreter 和 securer 直接使用 mlc_elir。三个消费方通过 semantic 获取实际符号和语义信息。
codegen 的开发依赖使用 builder 验证生成的 IR，但 codegen 的生产依赖没有 LLVM。
examples 依赖 manifest，开发依赖 syntax 验证语法。顶层 mlc 测试负责示例的编译运行验证。

根 package 输出五个可执行文件。`src/main.rs` 连接 CLI 和 dispatch，
`builder_main.rs` 连接编译 driver，`formatter_main.rs` 连接格式化和进度输出，
`example_main.rs` 连接示例浏览器与项目导出，`lsp_main.rs` 提供编辑器语言服务。
仅 mlc-build 的运行时导入表包含 LLVM-C.dll；Rust crate 拆分和运行时 DLL 加载是两件事。

现有类型的字段和语义保持不变。Operator、ValueType 和 ImportModule 由 syntax 定义，
semantic 在原 AST 路径重新导出，Temp 与真 AST 仍共享同一类型，并非复制两套定义。

跨 crate 不能为外部类型添加固有方法，因此后端方法通过扩展 trait 提供：

```rust
use mlc_codegen::{IrGenerator, SymbolIr};
use mlc_builder::plan::BuildPlan;
```

`llvm_func()` 属于 SymbolIr；IR 通过 IrGenerator 生成，由顶层 driver 编排
各模块、泛型实例和初始化入口。import 的递归发现与依赖校验由 BuildPlan 负责，
加载预编译产物由 builder 的 artifacts 模块负责，不再保留未实现的扩展接口。

公共常量和平台配置统一放在 `mlc_manifest`，使用方直接引用该 crate，不再通过各层重新导出。
默认目标通过 `mlc_manifest::Target::default()` 获取；架构和系统由编译期 cfg 确定，系统选择内置默认 ABI，
再正向生成 triplet、linker 和工具路径。需要跨目标时从默认配置覆盖架构、系统或 ABI。
builder 的构建脚本也正常依赖 `mlc_manifest`，不再通过路径包含其他模块的源码。
LLVM 的链接脚本仅属于 builder。原模块测试跟随模块迁移，parser 测试拆分在自己的 tests 目录。

## 验证

```powershell
cargo check --workspace
cargo test --workspace
cargo test -p mlc_type -p mlc_gsir -p mlc_statement -p mlc_context -p mlc_expression -p mlc_builtin -p mlc_elir -p mlc_syntax -p mlc_symbols -p mlc_instance -p mlc_eval -p mlc_semantic -p mlc_core
cargo check -p mlc_codegen
cargo run -p mlc
```

前端测试和 codegen 的普通编译检查不需要 LLVM；builder 测试、codegen 的 OBJ 验证测试和最终可执行程序需要现有 LLVM 安装。

# MLC 0.4.2 架构审查

本文按当前工作树记录实现和调整建议。长期约束见[设计决策](../design.md)，各 crate 的职责见 [Workspace 分层](workspace.md)。

## 前端调整进展与后续建议

[构建线程池](../../src/driver.rs)由 `-j` 控制，默认使用全部可用逻辑核心。项目目标、函数体和对象依赖图共享工作线程。解析上下文与跨线程实例抢占见[并行解析和实例抢占](core_resolution.md#并行解析和实例抢占)。

1. **前端已分离输出计划。** [frontend.rs](../../src/driver/frontend.rs) 负责分析和缓存会话，[output.rs](../../src/driver/frontend/output.rs) 负责 EIR 收尾、可达性与模块输出，[startup.rs](../../src/driver/frontend/startup.rs) 负责入口包装和初始化。LSP 无需创建输出计划。
2. **普通函数与泛型实例共用一次可达性遍历。** 先收集各模块和补充对象中的定义，再沿调用与取地址引用遍历。泛型模板的导出标记不会自动保留每个具体实例。导出模板所在模块的普通函数仍保守保留，后续可记录模板实际引用的私有符号以缩小集合。
3. **共享接口摘要。** [InterfaceSummary](../../crates/builder/src/artifacts/summary.rs) 收集导出函数的 Pure 判定、返回值借用来源和导出常量签名。[前端快照](../../src/driver/frontend/incremental.rs) 与[产物清单](../../crates/builder/src/artifacts.rs)使用同一份摘要。源码位置只从语法中移除，摘要中的用户符号名必须完整参与哈希。

## 各阶段共享的实现

| 维护入口 | 使用方与边界 |
| --- | --- |
| [前端 Pipeline](../../crates/builder/src/frontend.rs) | CLI、LSP、CTFE 共用模块加载、宏展开、声明发布、摘要安装、语义分析、返回来源推导、强制检查与实例收集。调用方决定诊断、缓存、布局及是否执行常量调用 |
| [EIR visitor](../../crates/core/src/ast/linear/visitor.rs) 和[操作数枚举](../../crates/core/src/ast/linear/operands.rs) | 统一结构遍历。间接调用的函数指针也是操作数。优化器自行决定控制流、存活性和指令删除 |
| [Callable 和 CallGraph](../../crates/core/src/ast/linear/call_graph.rs) | 函数与 Interface 以索引标识。Pure 沿实际调用反向传播，间接调用视为 Impure。可达性还保留取地址函数。借用来源分析按返回类型筛选实例，CTFE 保留自己的调用链诊断 |
| [资源析构](../../crates/core/src/ast/types/unit_type/resource.rs) | Pure、可达性和 LLVM 降低共用释放策略、聚合字段与联合体分支。静态分析保守枚举可能的释放，运行时只释放活跃分支 |
| [数值转换](../../crates/core/src/infer/numeric.rs) 和[标量求值](../../crates/core/src/constant_eval/scalar.rs) | 推断器判断各上下文允许的提升和常量表示范围。常量初值与 EIR 解释器共用标量转换、位模式、字符串首字节和切片边界 |
| [内建表](../../crates/builtin/src/table.rs) 和[调用检查](../../crates/core/src/ast/linear/build/call.rs) | 内建表声明每项操作的 unsafe 需求。外部 FFI 函数由属性提供身份，两者使用同一调用方权限检查 |

## 四类规则的维护入口

| 职责 | 入口 | 调用方提供的信息 |
|---|---|---|
| 推断 | [infer](../../crates/core/src/infer.rs)、[calls](../../crates/core/src/infer/calls.rs)、[numeric](../../crates/core/src/infer/numeric.rs) | 操作数、接收者、签名、显式绑定与源码位置。推断器负责绑定一致性、缺失参数和数值类型选择 |
| 符号 | [Resolution](../../crates/core/src/ast/symbols/resolution.rs)、[resolver](../../crates/core/src/ast/symbols/resolver.rs) | 当前作用域、名称、接收者类型。单文件和跨文件按同一顺序查询。已经解析的索引可以直接读取 |
| 求值 | [constant_eval](../../crates/core/src/constant_eval.rs)、[算术规则](../../crates/core/src/constant_eval/arithmetic.rs)、[EIR 折叠](../../crates/builder/src/eir/evaluation.rs) | 语义分析提供常量表达式，普通算术和数值比较共用规则。需要执行的常量调用经 Executor 交给宿主 CTFE。可选优化只将允许折叠的 EIR 交给解释器，失败时保留指令 |
| 模块来源 | [plan/paths](../../crates/builder/src/plan/paths.rs) | 项目目录、导入文件、逻辑模块路径和配置。扫描器消费解析结果并维护依赖图。增量校验复用同一搜索入口和候选目录 |

修改规则时应在对应入口增加测试。类型兼容性仍由类型自身定义，EIR 构建负责生成指令，模块搜索不决定符号访问权限。各阶段通过已解析的索引交换结果。

## 一次构建经过哪些边界

下图的箭头表示数据流。包之间的 Rust 依赖方向以 Cargo 清单为准。

```mermaid
flowchart TD
    A["CLI / Project.toml / profile"] --> B["BuildPlan · 解析来源与依赖"]
    S["源码 → Syntax IR"] --> B
    D["已校验的 .sym / 模板"] --> B
    I["mlc_builtin · 内建声明"] --> B
    B --> M["宏展开"]
    M --> C["Core · 符号、类型、立即实例化"]
    C --> Q["原生 CTFE · 宿主 worker"]
    Q -->|常量值| C
    C --> E["EIR"]
    E --> K["Securer · 静态检查"]
    K --> L["LSP 诊断"]
    K --> G["插入或标记运行期保护"]
    G --> O["可选折叠、局部消除、函数可达性"]
    O --> CG["Codegen · LLVM IR"]
    CG --> F["模块 IR"]
    CG --> T["实例与入口补充 IR"]
    F --> OBJ["LLVM 对象生成"]
    T --> OBJ
    OBJ --> OS["OS 链接"]
    OBJ --> EMB["Embedded 启动与链接"]
```

LSP 共用解析、符号和检查机制，跳过原生 CTFE 执行与目标代码生成。CTFE 固定使用宿主 ABI 和宿主布局，包括 `size<T>()`。Worker 只传递可序列化的值，字符串按内容复制，聚合值逐字段还原。

## 类型布局与传输

[Core 布局计算器](../../crates/core/src/ast/types/layout.rs)从当前符号环境取得 `TargetLayout`，按字节计算类型大小、对齐、数组步长和聚合字段偏移。普通编译传入目标布局，CTFE 传入宿主布局。类型限定符保留在类型身份中，底层存储布局相同。引用只计算自身的存储，避免递归展开所指类型。

单元按声明顺序排列字段，尾部填充计入数组步长。联合的标签和载荷分别对齐。字符串的长度字段是 `u64`，资源的第二个字段使用指针宽度。LLVM 调试信息和 CTFE 都使用这些偏移。CTFE 的数组描述只记录长度、步长和一份元素描述，传输槽的对齐仍由 Worker 协议规定。

C 头文件在类型注册之前检查声明大小。这个入口和 Core 共用 Rust 的 `Layout::extend` 规则，解析失败时报告源声明错误。当前 C 解析器只接受已有的 64 位数据模型。

## 17 项审查结果

| 编号 | 变更及边界 | 关键实现 |
| --- | --- | --- |
| A1、C1 | 先插入或标记保护，再优化。删除历史 CheckNonZero 指令链 | [EIR 流程](../../crates/builder/src/eir.rs) |
| A2、C2 | 检查指针输入与结果，移除地址序列化。CTFE 尺寸查询与执行统一使用宿主布局 | [边界检查](../../crates/core/src/ast/function/constant.rs)、[传输布局](../../crates/ctfe/src/layout.rs)、[尺寸查询](../../crates/core/src/ast/linear/build/builtin.rs) |
| A3 | 仅允许 global const 导出。记录常量与导出函数的 Pure 摘要，全局资源保持程序级生命周期 | [全局声明](../../crates/core/src/ast/module/global_initializer.rs)、[移动检查](../../crates/securer/src/moves.rs)、[接口摘要](../../src/driver/frontend/incremental.rs) |
| A4 | 定义模块提供全局存储。实例通过 external global 引用它，汇入补充 LLVM 模块 | [全局 IR](../../crates/codegen/src/globals.rs)、[实例输出](../../src/driver/frontend.rs) |
| A5 | 优化模式下统一遍历普通函数与实例的直接调用和取地址引用，保留外部入口、初始化、资源析构与实例依赖 | [可达性](../../crates/builder/src/eir/reachability.rs) |
| A6、A7 | 项目缓存损坏按未命中处理。安装包声明损坏终止构建并提示显式 setup | [缓存](../../crates/builder/src/artifacts/cache.rs)、[扫描](../../crates/builder/src/plan/scan.rs) |
| A8、B2 | 编译配置按实际来源选择。解析与增量监视共用候选目录信息 | [来源和路径](../../crates/builder/src/paths.rs)、[增量验证](../../src/driver/deps/validation.rs) |
| A9 | 优化阶段调用解释器折叠受限的纯整数和布尔表达式。失败时保留原表达式 | [折叠入口](../../crates/builder/src/eir.rs)、[解释器](../../crates/interpreter/src/lib.rs) |
| B1 | BuildPlan 携带已验证的声明产物，前端、LSP、调度器复用同一份内容 | [输入类型](../../crates/builder/src/plan.rs) |
| B3、B4 | 统一内建身份装配和双向名称映射，独立注册 crate | [注册表](../../crates/builtin/src/lib.rs)、[内建函数表](../../crates/builtin/src/table.rs) |
| B5、C3 | 泛型函数和方法共享实例化环境与键构造。拆小嵌套调用解析栈帧 | [实例化](../../crates/core/src/ast/function/instantiate.rs)、[回归用例](../../tests/borrow_cli.rs) |

## 内建能力的扩展路线

`mlc_core → mlc_builtin → mlc_syntax`。新 crate 只直接依赖语法层。内建名称、模块声明、参数数量、文档与操作标识放在这里。Core 保留依赖类型解析和 EIR 的检查，Codegen 负责目标操作。原 Core 路径继续转导出，已有消费方可逐步迁移。

新增能力时先确认普通库能否表达。确需原语时，分别验证内建模块命中、项目同名覆盖、参数诊断、优化前后语义和编辑器可见性。若注册表继续扩大，优先在 crate 内按模块拆表，保持唯一的入口。

## 配置与缓存

用户通过四种互斥 profile 选择优化与调试信息。CLI 显式选择覆盖项目配置。Default 两者都关，Debug 只开调试信息，Release 只开优化，RelWithInfo 两者都开。后端仍使用派生的布尔值。CTFE 固定 O3，`is_debug()` 恒为 false，缓存与目标 Profile 无关。

项目完整命中时可以跳过未使用的中间产物。后续需要读取它们时再验证并按需重建。包声明由 `mlc setup` 管理。编译器构建号控制序列化兼容性，升级后需重新准备旧包声明。

## 第一轮验证（拆分前端之前）

Windows 工作区执行 `cargo test --workspace --no-fail-fast`，按各测试程序汇总，1042 项通过，19 项标记为忽略，0 项失败。覆盖语言文档独立示例、CTFE、全局资源移动限制和四种 profile 互斥选择。

复合赋值读取左值时保留共享借用。标量和重载类型均拒绝右侧同时可变借用该左值。[回归测试](../../tests/compound_assign.rs)同时验证修改独立变量的副作用，以及左值位置只求值一次。

## 增量构建边界

未优化模块的所有定义都作为根，避免删除它们调用的实例。复用模块 IR 时，若上次存在实例，分析阶段会重新收集实例请求，可达性遍历使用复用模块优化前的引用。这可能多保留实例。新增的[增量用例](../../src/driver/frontend/incremental.rs)覆盖依赖实现变动后复用入口模块的情况。

## 后续补充的实现

1. [聚合来源映射](../../crates/securer/src/moves/borrow/routes.rs)在构造、整体传递及跨模块返回时保留字段和数组下标。读取 `Pair{@x, @y}` 的第一个引用只延续 `x` 的借用。动态下标与联合体载荷保守合并。[无源码回归](../../tests/borrow_cli.rs)验证参数换位、字段交换、数组元素选择和重借用。
2. 重借用保留接收者和底层数据的来源。直接转发引用字段按原来源传播。已分析的局部存储允许空来源，未知的间接存储保留输入借用。普通引用禁止显式使用 `null`，资源空句柄规则保留。
3. [模块产物](../../crates/builder/src/artifacts.rs)共用一次模板收集结果生成接口和 `.mg`。普通函数和非泛型常量函数的实现不进入模板包。泛型函数体的语义检查统一推迟至[实例化](../design.md#泛型函数体的检查时机)。
4. [实例输出](../../src/driver/frontend/output.rs)按限定符号名排序。当前编译线程完成降低和渲染，模块生成器共享声明、字符串池和调试编号，按顺序接收函数的 LLVM IR 字符串，最终输出一个 `instance.ll`。优化模式在生成文本前先统一计算可达性。

## 仅评估，尚未实施

| 项目 | 现有入口与依赖 | 待决定 |
|---|---|---|
| Driver | [目标配置](../../crates/builder/src/project.rs)还没有 Driver 类型。[前端](../../crates/builder/src/frontend.rs)可在 using 展开后接入注入阶段，复用宿主编译与缓存。还需生成 meta 对象的编解码逻辑 | 调用路径如何映射到具体 Driver 目标，批量输出是否允许混合多种声明 |
| LLVM LTO | [LLVM 发射](../../crates/builder/src/llvm.rs)按模块输出原生对象，[链接](../../src/driver/link.rs)消费对象。需要补充 bitcode 产物和对应的缓存身份 | Full 或 Thin，Release 自动启用或显式开启，缺少 bitcode 的预编译包如何参与 |
| 试探求值 | [折叠入口](../../crates/builder/src/eir/evaluation.rs)处理简单常量，[解释器](../../crates/interpreter/src/lib.rs)已有执行预算。需要限定可试探的无副作用 EIR，保留宿主环境语义 | 仅用于可选优化还是也参与强制求值，预算耗尽和不支持的指令如何回退，真实求值错误如何保留 |

精确模块依赖分析本轮保持原状。可达性分析仍采用保守根集合。

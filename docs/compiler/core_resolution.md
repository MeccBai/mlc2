# 符号查询与跨文件解析

[单文件符号表](../../crates/symbols/src/table.rs) 管理冻结声明、类型存储、全局绑定和实例表。[TargetSymbols](../../crates/symbols/src/target.rs) 在包级索引上管理跨文件查询、链接视图、并行实例任务和回退。语义层的 `PackageSymbolTable` 是 `TargetSymbols<CompilerModel>` 的别名。

`ResolveScope` 记录当前文件、直接导入、宏的词法环境与定义处解析状态。
[TypeContext](../../crates/symbols/src/statement/types.rs) 解析当前声明或函数的泛型绑定，使用共享类型存储即可运行。

## 数据与解析上下文

[共享索引](../../crates/core/src/index.rs) 以文件、槽位和标记类型区分身份。函数和方法的索引沿用相同的存储格式，但 Rust 类型不同。索引不需要引用完整声明。`FileId::TYPES` 保留给基础类型。[ArenaStore](../../crates/symbols/src/store.rs) 依据索引中的文件号路由查询，单个文件负责查找槽位。

函数和方法共用 [mlc_core 的签名定义](../../crates/core/src/signature.rs)。声明绑定由语义层完成，实例表直接使用签名中的索引和常量。类型兼容性和布局计算归 [mlc_type](../../crates/type/src/operations.rs)。

[符号访问](../../crates/symbols/src/resolution.rs) 按操作划分。只读查询接受 `dyn SymbolLookup`，写入通过 `SymbolStorage`，需要切换作用域或请求实例时使用 `dyn Resolution`。跨文件操作使用 `FileView` 和 `FileEdit`。例如宏体在定义文件中解析名字，展开产生的局部记录仍写入调用文件。

`TableModel` 用关联类型指定各编译阶段需要存储的值。`mlc_symbols` 持有查询、写入和实例请求接口，`mlc_semantic` [绑定具体模型并实现实例化回调](../../crates/context/src/ast/symbols/resolution.rs)。符号查询不会触发函数体编译。仅在需要构造实例时才调用回调。

[Config](../../crates/context/src/ast/config.rs) 用 `Arc<SessionConfig>` 共享文件、目标布局和构建模式。各 worker 独立维护诊断、语义索引、求值状态和分析状态。配置写入采用写时复制，已有 worker 保留原来的快照。

[StatementContext](../../crates/symbols/src/statement.rs) 保存函数内的作用域。绑定查询、环境参数和控制流分别通过 `BindingLookup`、`EnvironmentLookup` 和 `FlowContext` 访问。只读使用 `StatementView`，建立子作用域或修改绑定使用 `StatementScope`。`StatementBuilder` 构建 [共享语句](../../crates/core/src/statement.rs)，后续由 ELIR 降低流程消费。

## 声明冻结与实例存储

每个模块在 `declarations::parse` 成功后立即冻结声明。此时类型占位已回填，资源释放函数和运算符已绑定。普通构建、宿主 CTFE 和 LSP 都经过这个入口。解析失败的文件沿用原有错误恢复流程。

- `DeclarationTable` 保存名称、位置、using、运算符索引、基础类型映射和泛型函数及方法的语法模板。冻结后只读。
- `NamedArena` 将声明和动态实例分区存放。两区共享文件编号，索引中的区分标记使声明解析期间提前创建的实例也能保持原索引。冻结后仍可创建实例和回填实例占位。对声明的写入属于编译器内部错误。
- `InstanceTable` 按结构化实例键记录具体索引，保存函数与方法实例的 ELIR。类型实例和约束实例使用对应 arena 的动态区。`FileId::TYPES` 的结构类型继续使用只追加的驻留池。
- 全局绑定、初始化 ELIR、纯度、CTFE 资格和返回来源在分析或缓存恢复时填充，独立于冻结的声明。链接阶段为需要限定名或中断 ABI 的符号创建链接视图，保留原声明。

## 并行解析和实例抢占

CLI 在构建计划的拓扑序上维护签名发布窗口和函数体就绪队列。窗口容量为线程数的两倍，至少四个模块。首次遇到依赖边时先启动已有任务，后续窗口可以跨越多个依赖层级。每项直接依赖的摘要就绪后，消费者的未完成计数减一。计数归零且声明已发布的模块进入队列。缓存命中立即通知下游，重新分析的模块在批次提交并完成检查后通知下游。每批先恢复可复用的摘要，准备全局绑定并检查泛型定义，再把所有待分析模块的普通函数和方法交给[函数体调度器](../../crates/instance/src/schedule.rs)。同批共享一次实例抢占和提交。CLI 在本批快照上分出函数体工作视图，协调线程同时向批次主表追加窗口中的声明。正常路径直接移交语法树所有权，只有提交失败时才从构建计划恢复输入并重新展开宏。提交时保留新文件、导入关系和旧文件的实例增量。发生实例等待环时，预发布的声明与本批函数体一起回滚重放。

并发任务数取构建线程池大小和本批函数体数量的较小值。每个任务从原子游标领取工作，取得首个函数体后才创建解析视图。解析期间嵌套的宿主编译留在当前线程，避免持有实例所有权时窃取依赖该实例的任务。

[目标符号表的批次实现](../../crates/symbols/src/target.rs) 负责具体符号表的快照、提交与回退。每个 worker 独立维护解析作用域、局部绑定和递归链，每个函数体独立收集诊断和语义索引。声明、导出索引、已发布的动态签名和类型驻留池通过 `Arc` 共享。动态区按名称分配稳定索引，通过 `OnceLock` 发布。读取已发布的槽位无需持有分配锁。Unit 构造期间的占位仅创建它的 worker 可见。

[实例抢占表](../../crates/instance/src/tables.rs) 以当前存储文件和结构化实例键为身份。按键登记时短暂持锁，取得稳定的 `Arc` 槽位后通过两个 `OnceLock` 分别读取签名与最终结果。等待者使用槽位自己的条件变量，等待图单独加锁。首次请求者生成实例。函数和方法在签名就绪后立即通知等待方，调用方可以使用索引继续生成 ELIR。Unit 与泛型约束等到完整结果就绪。所有者未提交就退出时，等待方会收到失败通知。等待图发现尚无可用身份的环时，编译器放弃本轮增量，恢复类型池并沿单线程递归链重新分析。

本批任务结束后合并新增实例，按模块和函数体顺序合并诊断，完成资格分析。ELIR 安全检查覆盖本批的全局初始化、普通函数和新增实例，同一实例只检查一次。编译器在进入下一批之前发布接口摘要，以便下游判断缓存是否有效。宿主 CTFE 使用相同的解析路径，执行器按线程安装，LLVM 目标机由各线程独占。

## 入口

调用方完成文件发现和 id 分配，依赖优先准备其声明、模板和必要的全局变量：

```rust
dependency.export(&mut package);
dependency.analysis(&mut package);

package.set_imports(
    entry.config.file_id(),
    [dependency.config.file_id()],
);
entry.analysis(&mut package);
```

AST 的声明解析和 body 解析均自动使用 package 的查询范围。
未设置 imports 时，默认只有当前文件，不会因为某个文件已经加载而自动开放。
这里不负责从文件系统加载 import；构建编排器负责路径到 FileId 的映射。

直接解析一个类型时：

```rust
let mut symbols = package.resolve_context(config.file_id());
let ty = resolve_type(&mut config, temp_type, &mut symbols, type_context);
```

## 解析接口的职责

单文件 `SymbolTable` 和跨文件 `ResolveContext` 共享[一组能力接口](../../crates/symbols/src/resolution.rs)。调用方按实际需要选择最小接口。

| 接口 | 适用操作 |
|---|---|
| `TypeLookup` | 读取已知类型、模板和目标布局 |
| `TypeStorage` | 创建引用、限定类型或类型包，写入类型池 |
| `SymbolLookup` | 只读查找名称、签名、作用域、接口和导入关系，也能按索引读取类型 |
| `InferenceContext` | 组合 `SymbolLookup` 和 `TypeStorage`，用于泛型结构匹配和运算符推断 |
| `SymbolStorage` | 在推断环境上增加本地符号表写入，声明冻结规则仍然有效 |
| `ScopeControl` | 切换宏、文件或定义处环境，并恢复先前的作用域 |
| `InstanceProvider` | 显式请求实例或通知实例就绪 |
| `Resolution` | 组合 `SymbolStorage`、`ScopeControl` 和 `InstanceProvider`，用于可能触发实例化的完整语义分析 |

[路径查询](../../crates/symbols/src/path.rs) 与[接口查找](../../crates/symbols/src/interface.rs) 只读取查询环境。未命中时由语义层决定是否报错、尝试其他语义或显式请求实例。[实例表](../../crates/instance/src/tables.rs) 先复用当前文件已有的实例身份，再向共享抢占表提交请求。

[作用域切换](../../crates/symbols/src/scope.rs) 将宏定义处的名称查询环境和调用处存储分开。进入另一个文件会同时切换查找与存储。嵌套切换结束后，按相反顺序恢复各次切换保存的完整作用域。

## 搜索与取数据

- 泛型绑定仍优先于普通类型名字。
- 当前文件声明可访问私有类型、函数、接口及 using。
- 外部名字只能来自 imports 范围内的 searchable。
- inner 只对当前定义文件开放，不能搜索被导入文件的 inner。
- using 优先级最低，展开后的目标仍遵守相同范围。
- 表达式继续沿用已有 path 优先级，包括枚举值高于全局变量。

`lookup_in(name, scope)` 先检查名字的可见性。经过验证的导出别名可以指向间接依赖中的声明。此时按别名的定义环境取得最终目标，调用方没有因此获得对间接依赖的直接访问权限。

### using 展开表

依赖图构建完成后，[BuildPlan](../../crates/builder/src/plan/using.rs) 按拓扑顺序为每个模块准备一张 [UsingTable](../../crates/symbols/src/using.rs)。`UsingExpander` 沿本地别名链查找，记录当前路径以检查环，找到终点后一次填充整条路径。跨模块只查询已导入模块发布的导出别名。已知上游的最终目标后，无需在每次查找时重新走完整条链。

例如 `leaf` 导出 `Base = Point`，`mid` 声明 `using Local = leaf::Base` 和 `export using Public = Local`。`mid.sym` 的 `Symbols.UsingTable` 同时保存 `mid::Local` 和 `mid::Public`，两者都指向 `leaf::Point`。仅导入 `mid` 的文件可以使用 `mid::Public`，不能直接使用 `mid::Local` 或 `leaf::Point`。

表中只保存可跨进程使用的名称。原始声明保留可见性和源码位置。源码模块从 Syntax IR 展开，预构建模块从 `.sym` 直接恢复。宏展开、Core、CTFE、LSP 和接口哈希共用构建计划提供的结果。展开阶段只还原名称，目标存在性和合法性仍由 Core 在声明解析时检查。计算[接口哈希](../../crates/builder/src/artifacts/using.rs)时只取导出别名和公开声明依赖的别名，模板另外追踪自身用到的别名。

已经解析的 TypeIndex、FuncIndex、InterfaceIndex 按所属表访问。
`FileId(0)` 保留给 Package 共享类型池。基础类型、str、引用、数组、函数指针和
限定类型由 `TypeStorage` 按结构驻留。文件名称表保存这些类型的索引。
命名类型的索引仍指向声明文件。`TypeLookup` 负责跨表读取。
`Qualified` 只保存基础类型索引和限定标记，查找声明位置时先去限定。

名字权限不会截断已知类型的内部依赖。例如公开函数可以返回一个不可直接
搜索的私有类型，类型检查仍可访问这个 index；其成员访问仍检查 pub。
普通泛型对已知值调用关联接口属于类型关联操作，不要求泛型定义文件预先 import
未来调用方的类型模块，但仍检查 public/self 规则。直接书写模块符号路径
则仍需满足 import 范围。

限定值类型的缓存不会把外部私有类型的原名暴露到当前文件搜索空间，
即使之后重新发布当前文件的 inner 表，也不会变成可搜索声明。

## 泛型实例化

外部模板只有 exported 才能直接实例化；私有模板只能由同文件发起。
开始实例化后，使用定义文件的 Config、名字空间和 import 范围解析参数、
类型与 body，因此导出模板可以使用自己的私有 helper 和内部类型。

泛型 `const func` 额外使用[定义处解析](../../crates/context/src/ast/symbols/owner.rs)（`definition_site`）。进入模板所属模块的作用域后，先检查实参包含的具名类型能否在定义处解析。可见的转导出与别名遵循普通符号搜索规则。约束和函数体中的关联接口查询只使用定义处可见的实现，不回退到调用方提供的方法。退出实例化后恢复原查询范围。

实例及 body 存入定义文件的原始 arena。多个调用方按模板类别和索引、
有序类型索引及带类型的常量值复用实例。递归登记和已完成缓存共用
`InstanceKey`，显示名称只用于名称查找、诊断和链接。符号参数继续保留模板身份，
直到具体参数可用时再实例化。

返回调用方时恢复查询范围。外部模板产生错误时，将错误归类保留并定位到
调用方的实例化 Span，避免把另一份源码的 Span 交给调用方打印器。
失败实例撤销名字缓存，不会让后续调用拿到未完成的 symbol；已分配的
arena slot 不移动，以保证现存 index 不发生错位。

函数和 unit 可以声明常量泛型参数，例如 `func<T, const N: u64>` 与 `unit<T, const N: u64>`。类型参数写在前面，常量实参显式提供。实参按声明类型检查，支持整数、布尔值、浮点数、字符串、枚举及可在编译期求值的复合值。函数调用可用括号传入常量表达式，例如 `scale<f64, (1.0 + 0.5)>()`。

类型参数和常量值分别存储，两者共同决定实例身份。`[T:N]` 在实例化时解析长度，`N` 必须是能表示为 `usize` 的非负整数。

## 资源初始化与跨线程检查

`prepare_binding` 在局部变量声明处处理自定义资源。目标句柄是引用时，它先检查右值的表达式种类，再将直接函数调用的 `FuncAttribute::Ffi` 与资源的 `FfiPolicy` 匹配。普通变量、字段和索引中保存的引用不能在后续声明中提升。空值和已有资源移动沿用原有规则。检查不需要为每个引用保存来源历史。

当函数、方法或间接调用的返回类型带有 `#[async]#` 时，`check_async_transfer` 从实参和返回类型出发，检查引用、数组元素和 Unit 成员中的 `no_send` 策略。已访问的类型索引用于终止递归。借用有效期与任务解锁义务仍由后续安全检查处理。

`unsafe_create` 在 ELIR 中对应 `Intrinsic::Create`。直接传入聚合初始化式时，后端把新分配的地址用作字段写入目标。传入已存在的资源对象时，使用普通移动规则。`unsafe_delete` 复用单元素资源的递归析构和释放流程。裸引用本身不记录分配状态。

## 生成阶段

调用方可能在定义文件完成分析后触发新的实例化。完成队列按 `Callable` 通知前端，前端从定义文件的 `instances.functions` 或 `instances.interfaces` 读取实例。具体的摘要发布、检查和 LLVM IR 输出顺序见[构建管道](build_pipeline.md)。
`tests/build_pipeline.rs` 包含跨文件 AST、泛型 body 到 LLVM object 的验证。

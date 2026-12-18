# Core 跨文件解析

`PackageSymbolTable` 管理全部文件 arena、Config 和导出索引。
`ResolveScope` 只管理名字查询权限：当前文件和直接导入的文件 id。
`TypeContext` 保持原有职责，仅管理当前声明或函数的泛型绑定。

## 声明冻结与实例存储

每个模块在 `declarations::parse` 成功后立即冻结声明。此时类型占位已回填，资源释放函数和运算符已绑定。普通构建、宿主 CTFE 和 LSP 都经过这个入口。解析失败的文件沿用原有错误恢复流程。

- `DeclarationTable` 保存名称、位置、using、运算符索引、基础类型映射和泛型函数及方法的语法模板。冻结后只读。
- `NamedArena` 将声明和动态实例分区存放。两区共享文件编号，索引中的区分标记使声明解析期间提前创建的实例也能保持原索引。冻结后仍可创建实例和回填实例占位。对声明的写入属于编译器内部错误。
- `InstanceTable` 按结构化实例键记录具体索引，保存函数与方法实例的 EIR。类型实例和约束实例使用对应 arena 的动态区。`FileId::TYPES` 的结构类型继续使用只追加的驻留池。
- 全局绑定、初始化 EIR、纯度、CTFE 资格和返回来源在分析或缓存恢复时填充，独立于冻结的声明。链接阶段为需要限定名或中断 ABI 的符号创建链接视图，保留原声明。

## 并行解析和实例抢占

依赖模块按计划顺序分析。全局绑定准备好后，[函数体调度器](../../crates/core/src/ast/module/analysis.rs) 将同一模块的普通函数和方法交给构建共享的 Rayon 线程池。并发任务数取线程池大小和待处理函数体数量的较小值。每个任务从原子游标领取工作，取得首个函数体后才创建解析视图。解析期间嵌套的宿主编译留在当前线程，避免持有实例所有权时窃取依赖该实例的任务。

每个 worker 独立维护解析作用域、局部绑定和递归链，每个函数体独立收集诊断和语义索引。声明、导出索引、已发布的动态签名和类型驻留池通过 `Arc` 共享。动态区按名称分配稳定索引，通过 `OnceLock` 发布。读取已发布的槽位无需持有分配锁。Unit 构造期间的占位仅创建它的 worker 可见。

[实例抢占表](../../crates/core/src/ast/symbols/workers.rs) 以当前存储文件和结构化实例键为身份。首次请求者生成实例。函数和方法在签名就绪后立即通知等待方，调用方可以使用索引继续生成 EIR。Unit 与泛型约束等到完整结果就绪。所有者未提交就退出时，等待方会收到失败通知。等待图发现尚无可用身份的环时，编译器放弃本轮增量，恢复类型池并沿单线程递归链重新分析。

本模块的任务结束后合并新增实例，按原函数体顺序合并诊断，再统一进行资格分析、返回来源推导和安全检查。宿主 CTFE 使用相同的解析路径，执行器按线程安装，LLVM 目标机由各线程独占。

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

解析接口接受 `Resolution`，既可以使用这个 package 视图，也兼容原来的
单文件 `SymbolTable`。现有 AST 类型结构和 index 字段没有改变。

## 搜索与取数据

- 泛型绑定仍优先于普通类型名字。
- 当前文件声明可访问私有类型、函数、接口及 using。
- 外部名字只能来自 imports 范围内的 searchable。
- inner 只对当前定义文件开放，不能搜索被导入文件的 inner。
- using 优先级最低，展开后的目标仍遵守相同范围。
- 表达式继续沿用已有 path 优先级，包括枚举值高于全局变量。

`lookup_in(name, scope)` 先检查名字的可见性。经过验证的导出别名可以指向间接依赖中的声明。此时按别名的定义环境取得最终目标，调用方没有因此获得对间接依赖的直接访问权限。

### using 展开表

依赖图构建完成后，[BuildPlan](../../crates/builder/src/plan/using.rs) 按拓扑顺序为每个模块准备一张 [UsingTable](../../crates/core/src/ast/symbols/using.rs)。`UsingExpander` 沿本地别名链查找，记录当前路径以检查环，找到终点后一次填充整条路径。跨模块只查询已导入模块发布的导出别名。已知上游的最终目标后，无需在每次查找时重新走完整条链。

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

泛型 `const func` 额外使用[定义处解析](../../crates/core/src/ast/symbols/owner.rs)（`definition_site`）。进入模板所属模块的作用域后，先检查实参包含的具名类型能否在定义处解析。可见的转导出与别名遵循普通符号搜索规则。约束和函数体中的关联接口查询只使用定义处可见的实现，不回退到调用方提供的方法。退出实例化后恢复原查询范围。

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

`unsafe_create` 在 EIR 中对应 `Intrinsic::Create`。直接传入聚合初始化式时，后端把新分配的地址用作字段写入目标。传入已存在的资源对象时，使用普通移动规则。`unsafe_delete` 复用单元素资源的递归析构和释放流程。裸引用本身不记录分配状态。

## 生成阶段

调用方可能在定义文件完成分析后触发新的实例化。完成队列按 `Callable` 通知前端，前端从定义文件的 `instances.functions` 或 `instances.interfaces` 读取实例。具体的摘要发布、检查和 LLVM IR 输出顺序见[构建管道](build_pipeline.md)。
`tests/build_pipeline.rs` 包含跨文件 AST、泛型 body 到 LLVM object 的验证。

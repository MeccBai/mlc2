# Core 跨文件解析

`PackageSymbolTable` 管理全部文件 arena、Config 和导出索引。
`ResolveScope` 只管理名字查询权限：当前文件和直接导入的文件 id。
`TypeContext` 保持原有职责，仅管理当前声明或函数的泛型绑定。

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
对已知值调用关联接口同样属于类型关联操作，不要求泛型定义文件预先 import
未来调用方的类型模块，但仍检查 public/self 规则。直接书写模块符号路径
则仍需满足 import 范围。

限定值类型的缓存不会把外部私有类型的原名暴露到当前文件搜索空间，
即使之后重新发布当前文件的 inner 表，也不会变成可搜索声明。

## 泛型实例化

外部模板只有 exported 才能直接实例化；私有模板只能由同文件发起。
开始实例化后，使用定义文件的 Config、名字空间和 import 范围解析参数、
类型与 body，因此导出模板可以使用自己的私有 helper 和内部类型。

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

定义文件完成 analysis 后仍可能收到其他文件触发的新实例，所以其 AST.body
不是实例的实时总表。编排器应从 Package 中各文件的 `function_instances`
和 `interface_instances` 收集新 body，交给 generator 的去重机制处理。
`tests/build_pipeline.rs` 包含跨文件 AST、泛型 body 到 LLVM object 的验证。

# Driver 编译期代码生成

[Driver 构建和注入](../../src/driver/inject.rs) 复用 CTFE 的 `ExecutionEngine`。Driver 和目标程序分别构建，只有注入成功后的声明进入目标编译。LSP 仅读取构建发布的注入结果，详见 [LSP 实现](lsp-implementation.md)。用法见 [Driver 与反射](../language/macros.md#driver-与反射)。

## 入口和依赖

```toml
[[Project.Targets]]
Name = "logos"
Type = "driver"
Entry = "src/logos.mml"
```

每个 Driver Target 有且仅有一个非泛型、显式导出的 `driver func`，必须位于 Entry。消费者通过 `Requires` 声明依赖并在源码中显式 import。沿用模块依赖解析和环检测。Driver 项目也可以使用其他 Driver 的注入结果，不能直接调用 Driver 入口。构建 Driver 时允许使用其他模块的 const func。

```mml
import logos;
import std::meta;

enum Token(i32) {
    #[logos::regex("[0-9]+")]#
    Number(0)
};

inject logos::generate#(std::meta::code_of(Token));
```

路径由 Target 名和入口函数名组成。Driver 在宿主上构建一次，分发宿主动态库和已有格式的 `.sym`。符号记录入口及签名、输出解析方向、属性声明、宿主 triplet、实现哈希和构建号。

## 输入和可见性

允许多个参数。普通值沿用 CTFE 的合法值类型，调用点只接受立即可折叠的表达式。需要执行 const func 的表达式不能用作输入。`std::meta::code_of` 仅限 inject 实参，只反射当前文件中显式指定的原始声明。允许泛型定义，拒绝具体实例和宏声明。不能经由别名、转导出或跨文件反射注入结果。

条件筛选、类型名和 using 按目标平台处理。反射以 Syntax IR 和 UsingTable 为输入。结构化类型字段完全展开别名并使用完整限定名。函数体和表达式保留标准化 Token 文本，内部局部变量和语句不拆解。没有显式类型的全局声明不推断类型。缺省文本和列表使用空值，不传行列号。

### std::reflection 数据模型

通过 `import std::reflection;` 使用反射类型，例如 `std::reflection::Enum` 和 `std::reflection::Code<std::reflection::Module>`。调用点仍使用 `std::meta::code_of`。

标准库定义普通 Unit，编译器负责组装。文本使用有所有权的 String，列表使用 Vec。具名声明保留 name、full_name、可见性和适用的属性。按声明顺序传递以下数据。

| 对象 | 特有内容 |
| --- | --- |
| Function、Interface | 泛型参数、形参、返回类型、constant、完整函数体。方法另有 owner、has_self、mut_self、owned_self（按值接收时为 true），普通形参不含 self |
| Unit、Enum、Union | 字段、枚举底层类型及变体、联合成员类型，保留适用的泛型参数 |
| Generic、GenericParam | 类型及方法要求、参数约束、const_type、allow_reference |
| Resource | 资源类型、null 哨兵、release、ffi 三态、no_send 和泛型参数 |
| Global、Using | 全局类型、常量标记与初始化表达式，别名最终目标与宏标记 |
| Attribute、Parameter、Field、Variant | 属性名称和原始参数文本、参数类型及 environment、字段类型和可见性、变体值表达式 |

仅 Driver Entry 能用 `export attribute regex;` 等语法声明自定义属性。使用时必须写命名空间，未知或未导入的属性报错。位置由 Driver 检查，允许重复及未消费的属性。保留顺序。各 Driver 可读内置属性及自己声明的属性，向其提供的嵌套数据和正文同样需要过滤其他 Driver 的自定义属性。

## 输出与阶段顺序

`Code<T>` 是只有一个 `source: String` 的普通泛型 Unit。T 指定解析入口。单声明输出必须恰好匹配一条对应声明。`Code<Module>` 允许零条或多条混合声明。禁止通过填写反射对象生成声明。

1. 提取 import，建立依赖图，筛选目标条件，展开原始 using。原始别名不得引用注入结果。
2. 冻结原始声明视图，收集 inject 并组装参数。通过共享线程池和 Active 去重、并行执行。调用之间看不到彼此的输出。
3. 按源码顺序解析并追加结果，不替换已有声明。禁止生成 import、inject、driver func。允许生成普通宏、泛型、资源、常量函数、using 和使用已声明的自定义属性。重复定义沿用符号检查。
4. 对新增 using 增量展开，允许引用同批追加的声明。随后进入普通宏展开、声明解析、函数分析和 CTFE。生成代码经过正常检查，诊断绑定到本次 inject 位置。

## 执行和缓存

复用 CTFE 的宿主 Pipeline、ELIR 可达调用图检查、O3、全开 Safe、超时、Worker Pool 与输出捕获。宿主 OS 和指针宽度决定执行语义，is_debug 恒为 false。禁止可达的 IO、FFI 和函数指针调用。保留编译期打印通道，使用 `std::ctfe::error!()` 或 `std::ctfe::error!(text)`，主动终止当前求值并报告调用点。

编译器自动生成 Driver 的 Syntax IR 包装函数。Worker 通过统一字节入口传入参数。包装函数按入口签名还原即时值和反射对象，通过正常构造与移动语义管理 String 和 Vec，返回前将源码字节写入结果回调，按正常规则析构。日志与结果分开传输。禁止跨进程传递对象中的原生指针。普通 CTFE 保持原有类型限制。

每个 inject 独立缓存。缓存键覆盖构建号、宿主实现、入口契约、目标 triplet 和过滤后的输入内容。宿主结果及日志保存在 `build/driver-cache`，与调用位置无关。解析后的 Syntax IR 另按输出内容、目标、输出种类和调用位置缓存到 `build/.syntax`。移动调用点只需重新绑定语法位置。生成的声明参与前端缓存判定，带 Driver 依赖的构建跳过整目标快速命中，确保检查最新契约。失败时显示日志，成功时可通过 `--ctfe-out` 重放。

[普通输入](../../crates/builder/src/driver/immediate.rs) 使用宿主签名确定编码。定长数组和 Unit 递归按字段顺序传输，枚举传声明序号。[反射输入](../../crates/builder/src/driver/reflection.rs) 取自目标的原始声明。字符串按字节长度及 UTF-8 数据编码，列表按长度及元素编码。[包装函数](../../crates/ctfe/src/driver_bridge.rs) 只在宿主构建时生成。回调由编译器插入，用户入口仍接受可达性检查。

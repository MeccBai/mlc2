# 内置示例指南

在终端运行 `mlc example` 打开浏览器。左侧按主题选择示例，右侧预览项目文件。按 `↑`、`↓` 切换示例，`Tab`、`Shift+Tab` 切换文件，`PgUp`、`PgDn` 翻页，`←`、`→` 横向滚动。也可以点击示例名称，用滚轮浏览。按 `Q` 或 `Esc` 退出。

按 `G` 或点击底部的 **Generate project**，在当前目录生成与示例同名的项目。指定其他输出路径时使用 `-o`。目标目录必须是新目录。普通示例生成 `Project.toml` 和 `src/main.mml`，多模块、Driver 和嵌入式示例保留各自的完整项目结构。

```powershell
mlc example unions -o unions
cd unions
mlc run
```

单文件示例也可以直接保存源码运行。非交互环境中，省略名称会输出与 `mlc example list` 相同的文本。

```powershell
mlc example list
mlc example associated-generics > swap.mml
mlc run swap.mml
```

表格按 `mlc example list` 的顺序排列。点击示例名可以查看源码。保存时可以自定文件名，运行时使用保存的文件名。
示例入口的注释列出学习要点和预期输出，正常运行的退出码均为 0。
`mlc example <名称>` 只打印示例内容，不执行程序。

| 阶段 | 名称 | 学习内容 |
|---|---|---|
| 基础 | [hello-world](../../crates/examples/sources/hello_world.mml) | main、import、std::println! |
| 基础 | [variables](../../crates/examples/sources/variables.mml) | 可变变量、不可变绑定、常量与数值转换 |
| 基础 | [arrays](../../crates/examples/sources/arrays.mml) | 固定数组、索引、按字节长度构造字符串视图 |
| 基础 | [control-flow](../../crates/examples/sources/control_flow.mml) | for 的半开区间、条件分支、match |
| 基础 | [while-loops](../../crates/examples/sources/while_loops.mml) | while、break、continue |
| 基础 | [references](../../crates/examples/sources/references.mml) | @、@mut、$ 与引用可变性 |
| 基础 | [compound-assignment](../../crates/examples/sources/compound_assignment.mml) | 复合赋值时下标只求值一次 |
| 函数与泛型 | [functions](../../crates/examples/sources/functions.mml) | 参数、返回值、递归 |
| 函数与泛型 | [const-functions](../../crates/examples/sources/const_functions.mml) | 编译期求值、循环与递归 |
| 函数与泛型 | [aliases](../../crates/examples/sources/aliases.mml) | 类型别名与函数别名 |
| 函数与泛型 | [pipelines](../../crates/examples/sources/pipelines.mml) | 单值传入、参数拆分与连续调用 |
| 函数与泛型 | [lazy-pipes](../../crates/examples/sources/lazy_pipes.mml) | 惰性映射、过滤、截取、双路 zip 与容器收集 |
| 函数与泛型 | [function-pointers](../../crates/examples/sources/function_pointers.mml) | function_get 与回调 |
| 函数与泛型 | [generics](../../crates/examples/sources/generics.mml) | 普通泛型函数的推断与显式参数 |
| 函数与泛型 | [associated-generics](../../crates/examples/sources/associated_generics.mml) | 从两组引用参数推断 Base::swap 的类型 |
| 函数与泛型 | [constraints](../../crates/examples/sources/constraints.mml) | && 合并类型、符号与位宽约束 |
| 函数与泛型 | [environment](../../crates/examples/sources/environment.mml) | 按名提供 env 参数，显式覆盖时传入全部参数 |
| 函数与泛型 | [operator-env](../../crates/examples/sources/operator_env.mml) | 带环境参数的 Add 重载 |
| 函数与泛型 | [documented-api](../../crates/examples/sources/documented_api.mml) | 泛型函数的结构化文档 |
| 类型与资源 | [units](../../crates/examples/sources/units.mml) | 字段顺序初始化与 pub |
| 类型与资源 | [generic-units](../../crates/examples/sources/generic_units.mml) | Box<T> 构造与结构化泛型推断 |
| 类型与资源 | [index-operators](../../crates/examples/sources/index_operators.mml) | Index、IndexMut 与显式解引用 |
| 类型与资源 | [methods](../../crates/examples/sources/methods.mml) | 按值与借用接收者、点号与箭头 |
| 类型与资源 | [enums](../../crates/examples/sources/enums.mml) | 枚举类型与穷举匹配 |
| 类型与资源 | [unions](../../crates/examples/sources/unions.mml) | 带数据的候选类型与解包 |
| 类型与资源 | [if-variant](../../crates/examples/sources/if_variant.mml) | 用 if val 和 if var 按类型解包 |
| 类型与资源 | [globals](../../crates/examples/sources/globals.mml) | 全局常量、只依赖常量的初始化函数与局部可变副本 |
| 类型与资源 | [memory](../../crates/examples/sources/memory.mml) | 分配、初始化、显式释放 |
| 类型与资源 | [resources](../../crates/examples/sources/resources.mml) | 借用作用域、move 与自动释放 |
| 类型与资源 | [virtual-dispatch](../../crates/examples/sources/virtual_dispatch.mml) | [动态分发](virtual-dispatch.md)中的只读借用、可写借用与 `res` 所有权转移 |
| 类型与资源 | [resource](../../crates/examples/sources/resource.mml) | 自定义句柄策略和移动后的清理 |
| 类型与资源 | [unsafe-object](../../crates/examples/sources/unsafe_object.mml) | 创建单个对象、访问字段地址、删除时释放资源成员 |
| 类型与资源 | [generic-resource](../../crates/examples/sources/generic_resource.mml) | 泛型资源策略 |
| 类型与资源 | [nested-resources](../../crates/examples/sources/nested_resources.mml) | 嵌套资源的空值初始化和替换 |
| 类型与资源 | [iterator-lifetime](../../crates/examples/sources/iterator_lifetime.mml) | 迭代器最后一次使用后扩容 |
| 类型与资源 | [two-phase-borrow](../../crates/examples/sources/two_phase_borrow.mml) | 可变调用的实参求值期间读取接收者 |
| 并发 | [async-read](../../crates/examples/sources/async_read.mml) | Windows 重叠文件读取，在 join 前执行独立计算 |
| 并发 | [threads](../../crates/examples/sources/threads.mml) | 显式原子内存序、线程启动和 join |
| 并发 | [shared-owners](../../crates/examples/sources/shared_owners.mml) | `Rc` 的局部共享、`Arc` 跨线程共享和引用计数 |
| 并发 | [mutex](../../crates/examples/sources/mutex.mml) | 在同一个 `MutexRef` 作用域内更新两个字段 |
| 宏 | [macros](../../crates/examples/sources/macros.mml) | `args.types`、`Tuple(args)`、`Args(saved)` 和 `static for` |
| 宏 | [type-bound-macros](../../crates/examples/sources/type_bound_macros.mml) | `macro<T>`、字段反射、接口绑定和 `macro unit` |
| 宏 | [operator-pack](../../crates/examples/sources/operator_pack.mml) | Add 重载和带约束的 Pack |
| 宏 | [meta-options](../../crates/examples/sources/meta_options.mml) | 遍历 union 候选和枚举字面量 |
| 宏 | [meta-auto-call](../../crates/examples/sources/meta_auto_call.mml) | 经一层引用调用 Display |
| 标准库 | [strings](../../crates/examples/sources/strings.mml) | std::String、append、clone、非持有字符串视图 |
| 标准库 | [vectors](../../crates/examples/sources/vectors.mml) | 拼接、比较、可写下标 |
| 标准库 | [formatting](../../crates/examples/sources/formatting.mml) | format!、print!、println!、转义花括号 |
| 标准库 | [display](../../crates/examples/sources/display.mml) | 自定义 format 接口与 Display 约束 |
| 标准库 | [ranges](../../crates/examples/sources/ranges.mml) | 半开区间、步长、只读引用绑定 |
| 标准库 | [mutable-iterator](../../crates/examples/sources/mutable_iterator.mml) | 自定义迭代器、可写引用绑定 |
| 标准库 | [iterator-constraints](../../crates/examples/sources/iterator_constraints.mml) | 比较 `IterValue<T>` 和 `I::Item`，在约束中给关联类型取别名 |
| 标准库 | [native-str](../../crates/examples/sources/native_str.mml) | 只读字符串、可写视图、UTF-8 首字节 |
| 标准库 | [bit-operations](../../crates/examples/sources/bit_operations.mml) | std::bit、位标志、整数类型上限 |
| 标准库 | [option](../../crates/examples/sources/option.mml) | 处理 get 的有值和空值分支 |
| 标准库 | [option-mut](../../crates/examples/sources/option_mut.mml) | 借助 get_mut 和 match 修改元素 |
| 标准库 | [result](../../crates/examples/sources/result.mml) | 返回并匹配带类型的错误 |
| 标准库 | [standard-packs](../../crates/examples/sources/standard_packs.mml) | 同构参数包构造向量及求和 |
| 互操作 | [ffi-resource](../../crates/examples/sources/ffi_resource.mml) | 用 `ffi = only` 接管 C 分配的指针，移动后只释放一次 |
| 互操作 | [c-interop](../../crates/examples/sources/c_interop.mml) | 在 `#[unsafe]#` 函数中调用 C 的 `printf`，传递 NUL 终止字符串 |
| 项目 | [specialization](../../crates/examples/sources/specialization/src/main.mml) | 枚举常量特化、显式导入实现与 Lambda 绑定 |
| 项目 | [multi-module](../../crates/examples/sources/multi-module/src/main.mml) | 通过三个模块比较气象站读数，演示导入、批量转导出与泛型推断 |
| 项目 | [embedded](embedded.md) | STM32F103C8T6 固件。运行 `mlc example embedded -o firmware`，进入目录后执行 `mlc build --release` |
| 项目 | [driver](../../crates/examples/sources/driver) | 反射枚举并为每个成员生成名称匹配分支 |

## 从约束到特化

- `mlc example constraints` 用 `&&` 组合整数、有符号和最小位宽要求。把 `twice(21)` 改成 `twice(cast<u32>(21))`，可观察有符号要求如何排除无符号整数。
- `mlc example iterator-constraints` 用两种方式读取同一个值。`first` 从 `IterValue<T>` 得到元素类型，`read` 则直接返回 `I::Item`。`using Value = I::Item;` 只在约束中引入一个名字，调用方无需再提供 `Value`。
- `mlc example macros` 展示异构值怎样保存和再次展开。`save!` 用 `args.types` 确定返回类型，用 `Tuple(args)` 保存值，最后由 `show_each!` 逐个格式化。尝试把 `save!` 的第二个参数换成字符串，观察输出顺序。

### 枚举特化项目

```powershell
mlc example specialization -o discounts
cd discounts
mlc run
```

输出为 `Fixed: 175, Percent: 170`。[pricing.mml](../../crates/examples/sources/specialization/src/pricing.mml) 声明模板，另两个模块分别实现固定折扣和有上限的百分比折扣。入口用 `std::lambda` 绑定原价。删掉 `import percent;` 再构建，可以看到只导入模板时缺少特化的诊断。

## 多模块项目

```powershell
mlc example multi-module -o weather
cd weather
mlc run
```

`src/weather/reading.mml` 定义泛型类型 `Reading<T>` 和函数 `warmer`。`src/weather.mml` 显式导入 `weather::reading`，用 `export using _` 批量转导出这两个名称。入口文件通过 `weather` 使用它们，输出 `Harbor: 24 C`。

## Driver 项目

`mlc example driver` 展示完整示例。在仓库的 [driver 目录](../../crates/examples/sources/driver) 中可以直接运行 `mlc run app`。使用已安装的新版 mlc 时，在空目录中执行以下命令。

```powershell
mlc example driver -o demo
cd demo
mlc run app
```

[main.mml](../../crates/examples/sources/driver/main.mml) 用 `std::meta::code_of(State)` 把枚举传给 [names.mml](../../crates/examples/sources/driver/names.mml)。生成器按成员名称生成 `state_name` 函数，运行后输出 `Idle -> Running -> Done`。

试着在 `Done(42)` 前添加 `Paused(20),`，再把第二个调用改为 `state_name(State::Paused)`。重新运行后应看到 `Idle -> Paused -> Done`。

## 资源和并发练习

```powershell
mlc example unsafe-object > unsafe_object.mml
mlc run unsafe_object.mml
mlc example mutex > mutex.mml
mlc run mutex.mml
```

- 在 `unsafe-object` 中，观察 `value=42` 后的 `released=7`。对象持有的票据随 `unsafe_delete` 一起释放。
- 在 `ffi-resource` 中，试着将 `malloc` 的返回值先存进局部变量，再用它初始化资源。编译器会拒绝这种提升。移动已经建好的资源则合法。
- 在 `shared-owners` 中，观察工作线程结束后主线程的 `Arc` 还剩几个所有者。
- 在 `mutex` 中，每批工作同时更新件数与总价。两个线程完成后应得到 `items=200 total=600`。

## 组合标准库模块

`mlc example lazy-pipes -o lazy-pipes` 生成一个从数据源构造惰性管道的项目。要用序号作为键，可以把构造 `table` 的整条管道换成 `items.iter() | std::pipe::enumerate | std::HashMap::from_iter`。需要三路或更多输入时，参见 [group!](collections-extra.md#多路分组)。想观察结果时，导入 `std::reflect`，将 `table.iter()` 传给 `std::reflect::dump_items`。

- [集合](collections-extra.md)收录不同访问模式、元素约束和遍历顺序。
- [文件系统](fs.md)展示如何在返回 `Result` 的函数中打开、读取和自动关闭文件。
- [线程同步](sync.md)介绍读写守卫、一次性初始化、通道关闭和屏障复用。

## 其他提示

注意 `unit<T> Box` 与 `impl Base { func<T>` 的泛型归属不同：前者参数属于类型，
后者参数属于函数。当前关联泛型示例使用普通 `unit Base {} }`，
调用写 `Base::swap<i32>(...)`，不能写成 `Base<i32>::swap(...)`。

运行 `mlc example macros` 查看直接调用的宏源码，运行 `mlc example type-bound-macros` 查看生成接口的宏源码。完整展开规则见 [宏文档](macros.md)。语法总览见 [语言文档](language.md)。

普通输出统一使用标准库宏。通用占位符为 `{}`，整数还支持 `{:x}`、`{:X}`、`{:b}` 和 `{:o}`。字面量花括号写成 `{{` / `}}`。
浮点数不支持精度格式串，因此关联泛型示例中的 `80.0` 输出为 `80`。
`println!("")` 输出空行，`print!` 不自动换行。详见 [格式化说明](formatting.md)。

# 内置示例指南

每份示例都是独立的 `.mml` 程序，无需 Project.toml。`mlc example list` 会显示当前示例总数。

```powershell
mlc example list
mlc example associated-generics > swap.mml
mlc run swap.mml
```

保存后的文件名可以任意指定；源码注释中的运行命令使用示例的原始文件名。
每份源码头部列出学习要点和预期输出，正常运行的退出码均为 0。
`mlc example <名称>` 只打印源码，不执行程序。

| 阶段 | 名称 | 学习内容 |
|---|---|---|
| 基础 | hello-world | main、import、std::println! |
| 基础 | variables | 可变变量、不可变绑定、常量与数值转换 |
| 基础 | arrays | 固定数组、索引、按字节长度构造字符串视图 |
| 基础 | control-flow | for 的半开区间、条件分支、match |
| 基础 | while-loops | while、break、continue |
| 基础 | references | @、@mut、$ 与引用可变性 |
| 函数与泛型 | functions | 参数、返回值、递归 |
| 函数与泛型 | const-functions | 编译期求值、循环与递归 |
| 函数与泛型 | aliases | 类型别名与函数别名 |
| 函数与泛型 | pipelines | 单值传入、参数拆分与连续调用 |
| 函数与泛型 | function-pointers | function_get 与回调 |
| 函数与泛型 | generics | 普通泛型函数的推断与显式参数 |
| 函数与泛型 | associated-generics | Base::swap(...) 与 Base::swap<f64>(...) |
| 函数与泛型 | constraints | && 合并类型、符号与位宽约束 |
| 类型与资源 | units | 字段顺序初始化与 pub |
| 类型与资源 | generic-units | Box<T> 构造与结构化泛型推断 |
| 类型与资源 | methods | self、mut self、点号与箭头 |
| 类型与资源 | enums | 枚举类型与穷举匹配 |
| 类型与资源 | unions | 带数据的候选类型与解包 |
| 类型与资源 | globals | 全局 const、运行期 val 与局部可变副本 |
| 类型与资源 | memory | 分配、初始化、显式释放 |
| 类型与资源 | [unsafe-object](../../crates/examples/sources/unsafe_object.mml) | 创建单个对象、访问字段地址、删除时释放资源成员 |
| 类型与资源 | resources | 借用作用域、move 与自动释放 |
| 宏 | macros | 自定义 `macro func`、固定参数、异构参数包和 `static for` |
| 宏 | type-bound-macros | `macro<T>`、字段反射、接口绑定和 `macro unit` |
| 标准库 | strings | std::String、append、clone、非持有字符串视图 |
| 标准库 | formatting | format!、print!、println!、转义花括号 |
| 标准库 | display | 自定义 format 接口与 Display 约束 |
| 标准库 | ranges | 半开区间、步长、只读引用绑定 |
| 标准库 | mutable-iterator | 自定义迭代器、可写引用绑定 |
| 标准库 | iterator-constraints | 带类型参数的 Iterator<T> 约束 |
| 标准库 | native-str | 只读字符串、可写视图、UTF-8 首字节 |
| 标准库 | bit-operations | std::bit、位标志、整数类型上限 |
| 基础 | compound-assignment | 复合赋值时下标只求值一次 |
| 函数与泛型 | environment | 按名提供 env 参数，显式覆盖时传入全部参数 |
| 函数与泛型 | operator-env | 带环境参数的 Add 重载 |
| 函数与泛型 | documented-api | 泛型函数的结构化文档 |
| 类型与资源 | index-operators | Index、IndexMut 与显式解引用 |
| 类型与资源 | resource | 自定义句柄策略和移动后的清理 |
| 类型与资源 | generic-resource | 泛型资源策略 |
| 类型与资源 | nested-resources | 嵌套资源的空值初始化和替换 |
| 借用 | iterator-lifetime | 迭代器最后一次使用后扩容 |
| 借用 | two-phase-borrow | 可变调用的实参求值期间读取接收者 |
| 并发 | threads | 显式原子内存序、线程启动和 join |
| 并发 | [shared-owners](../../crates/examples/sources/shared_owners.mml) | `Rc` 的局部共享、`Arc` 跨线程共享和引用计数 |
| 并发 | [mutex](../../crates/examples/sources/mutex.mml) | 在同一个 `MutexRef` 作用域内更新两个字段 |
| 宏 | operator-pack | Add 重载和带约束的 Pack |
| 宏 | meta-options | 遍历 union 候选和枚举字面量 |
| 宏 | meta-auto-call | 经一层引用调用 Display |
| 标准库 | vectors | 拼接、比较、可写下标 |
| 标准库 | option | 处理 get 的有值和空值分支 |
| 标准库 | option-mut | 借助 get_mut 和 match 修改元素 |
| 标准库 | result | 返回并匹配带类型的错误 |
| 标准库 | standard-packs | 同构参数包构造向量及求和 |
| 互操作 | c-interop | C ABI、printf、NUL 终止字符串 |
| 互操作 | [ffi-resource](../../crates/examples/sources/ffi_resource.mml) | 用 `ffi = only` 接管 C 分配的指针，移动后只释放一次 |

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

## 其他提示

注意 `unit<T> Box` 与 `Base::func<T>` 的泛型归属不同：前者参数属于类型，
后者参数属于函数。当前关联泛型示例使用普通 `unit Base {}`，
调用写 `Base::swap<i32>(...)`，不能写成 `Base<i32>::swap(...)`。

运行 `mlc example macros` 查看直接调用的宏源码，运行 `mlc example type-bound-macros` 查看生成接口的宏源码。完整展开规则见 [宏文档](macros.md)。语法总览见 [语言文档](language.md)。

普通输出统一使用标准库宏。格式化当前只支持 `{}` 占位符，字面量花括号写成 `{{` / `}}`；
浮点数不支持精度格式串，因此关联泛型示例中的 `80.0` 输出为 `80`。
`println!("")` 输出空行，`print!` 不自动换行。详见 [格式化说明](formatting.md)。

# EIR 迁移

前端从语法层的 TempExpr 构建带类型的操作数，随后把指令追加到函数的 LinearBody。语句引用表达式的指令范围、结果和源码位置，分支与循环继续由结构化语句表示。

- [构建入口](../../crates/core/src/ast/linear/build.rs) 处理普通表达式和宏展开结果。直接、间接、关联及泛型调用共享已解析的参数类型。内建和函数地址也从这里构建。
- [绑定初始化](../../crates/core/src/ast/statement/variable.rs) 将声明类型传入 EIR，保留数组元素检查、零填充、全局初始化与资源转移。显式赋值在读取完右侧之后才写入目标。
- [常量求值](../../crates/core/src/constant_eval/value.rs) 通过 materialize 求值。局部常量在 CTFE worker 中可以保留延迟状态，调用方据上下文判断是否需要即时值。
- [共享操作数](../../crates/core/src/ast/operand.rs) 提供字面量、投影和中缀求值顺序。旧表达式树及 planner 已移除。

## 取引用与子借用

直接取引用时，`@p` 生成 `RefOf`，`@mut p` 生成 `MutRefOf`。对成员、下标或解引用的结果取引用时，`SubRef` 的 `place` 指向已有的寻址结果，`mutable` 记录本次借用是否可写。沿着 `place` 的定义可以追溯父位置和每一级投影。

例如 `@mut a[i].x` 的关键指令如下，省略类型和源码位置。

~~~text
%0 = IndexBase a
%1 = IndexAddress %0, i
%2 = MemberAddress %1, x
%3 = SubRef mut %2
~~~

`@p` 借用变量自身的存储，`@mut $p` 由 `DerefAddress` 和 `SubRef` 对其指向的位置再借用。普通赋值 `a[i].x = 1` 只需要寻址和写入，不创建子借用。

## 后端检查与优化

securer 在优化前检查资源 move 和引用返回。编译期求值检查整数溢出、除零和有符号最小值对 -1 的除法与取余。普通运行期加减乘不插入溢出检查。启用 `Divide` 时，后端在整数除法与取余前检查这三种 UB，失败时向标准错误写入 `[Safe]` 和原因，再执行 `llvm.trap`。浮点除零遵循 IEEE 754，非零有限数除以零得到带符号的无穷大，零除以零得到 NaN。引用参数、含引用的聚合参数和 receiver 都可能提供返回引用的来源。

Project.toml 的 `[Safe]` 仅控制运行时保护，默认全部开启。已知长度的数组下标若在编译期可确定越界，会直接报错。`ArrayBounds` 控制动态下标的运行时检查。

~~~toml
[Safe]
Divide = true
ArrayBounds = true

[Safe.Debug]
ArrayBounds = true

[Safe.Release]
ArrayBounds = false
~~~

移动、生命周期和借用检查始终执行。生命周期检查判断引用是否超出来源的有效期，包括返回局部引用、向函数外写入局部引用和离开作用域后使用。借用检查识别活跃借用与读取、写入、移动和其他借用之间的冲突。

普通构建和 CTFE 共用 EIR 静态检查路径。LLVM 后端对函数定义和直接调用的 `$mut T` 与 `mut self` 参数使用 [`noalias`](https://llvm.org/docs/LangRef.html#parameter-attributes)。`unsafe` 代码也遵守该契约。共享引用、资源所有者、指向 `#[atomic]#` unit 的引用、外部 FFI 声明和间接调用点不添加此标记。指针传递方式与返回值 ABI 保持不变。

各项按字段覆盖，未指定的字段继承 `[Safe]`，统一配置中未指定的字段默认开启。`default` 和 `debug` 使用 `[Safe.Debug]`，`release` 和 `rel-with-info` 使用 `[Safe.Release]`。构建模式同时确定优化、调试信息和安全配置分组。上例只在发布构建中关闭动态数组越界检查。旧配置项 `IntegerOverflow` 和 `DivisionByZero` 已删除。

静态检查完成后先插入或标记运行期保护。启用优化时，解释器尝试折叠受限的纯整数和布尔表达式，optimizer 再删除不可达语句、无副作用的未使用局部值和死指令。最后在同一构建计划中统一检查普通函数、方法和泛型实例的可达性，保留外部入口、全局初始化引用、资源释放函数以及未优化模块的定义。普通函数仍按模块输出，实例统一进入补充对象。

interpreter 提供常量参数函数执行和单个 EIR 表达式折叠。函数执行只允许同模块调用和解释器支持的内建操作。构建中的原生 CTFE 仍由原有执行器处理。

## 返回引用来源摘要

前向分析在每个可达的 `return` 收集返回值可能借用的参数，跨分支取并集。参数从 0 编号，带 receiver 的方法把 `self` 计作第 0 个参数。结构体、数组和 union 内的引用共用一组来源，不区分返回值的具体字段。

例如 `first(a:$i32,b:$i32)` 只返回 `a` 时摘要为 `[0]`，根据条件返回任意一个参数时为 `[0,1]`。调用处仍检查全部实参的访问冲突，只有摘要选中的借用随结果继续传播。空列表表示没有参数来源。间接调用和缺少摘要的外部声明保守合并所有实参来源。

导出函数和接口的摘要按语义符号名写入 `.sym` 的 `Symbols.ReturnSources`，参与接口哈希。私有函数仅在分析期间传播来源。泛型在获得具体实例后分析。更改返回来源会触发调用方重新检查，即使参数和返回类型完全没变。

## 验证

~~~powershell
cargo check --workspace --all-targets
cargo test -p mlc_core -p mlc_codegen --lib
cargo test --test build_pipeline --test constant_eval --test numeric_limits --test function_pointer --test lsp_cli --test resources --test union --test compound_assign --test stdlib_cli -- --test-threads=1
~~~

# EIR 迁移

前端从语法层的 TempExpr 构建带类型的操作数，随后把指令追加到函数的 LinearBody。语句引用表达式的指令范围、结果和源码位置，分支与循环继续由结构化语句表示。

- [构建入口](../../crates/semantic/src/ast/linear/build.rs) 通过 [mlc_expression](../../crates/expression/src/lib.rs) 处理普通表达式和宏展开结果。直接、间接、关联及泛型调用共享已解析的参数类型。内建和函数地址也从这里构建。
- [绑定初始化](../../crates/semantic/src/ast/statement/variable.rs) 将声明类型传入 EIR，保留数组元素检查、零填充、全局初始化与资源转移。显式赋值在读取完右侧之后才写入目标。
- [常量求值](../../crates/eval/src/value.rs) 通过 materialize 求值。局部常量在 CTFE worker 中可以保留延迟状态，调用方据上下文判断是否需要即时值。
- [共享操作数](../../crates/semantic/src/ast/operand.rs) 提供字面量与投影。[EIR](../../crates/eir/src/lib.rs) 定义中缀求值顺序，[线性化器](../../crates/eir/src/lower.rs) 将已解析的表达式转换为指令。旧表达式树及 planner 已移除。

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

普通构建和 CTFE 共用 EIR 静态检查路径。参见[借用分析与任务解锁](borrowing.md)及其对 [LLVM 内存访问约定](borrowing.md#llvm-内存访问约定)的影响。

各项按字段覆盖，未指定的字段继承 `[Safe]`，统一配置中未指定的字段默认开启。`default` 和 `debug` 使用 `[Safe.Debug]`，`release` 和 `rel-with-info` 使用 `[Safe.Release]`。构建模式同时确定优化、调试信息和安全配置分组。上例只在发布构建中关闭动态数组越界检查。旧配置项 `IntegerOverflow` 和 `DivisionByZero` 已删除。

静态检查完成后先插入或标记运行期保护。启用优化时，解释器尝试折叠受限的纯整数和布尔表达式，optimizer 再删除不可达语句、无副作用的未使用局部值和死指令。最后在同一构建计划中统一检查普通函数、方法和泛型实例的可达性，保留外部入口、全局初始化引用、资源释放函数以及未优化模块的定义。普通函数仍按模块输出，实例统一进入补充对象。

interpreter 提供常量参数函数执行和单个 EIR 表达式折叠。函数执行只允许同模块调用和解释器支持的内建操作。构建中的原生 CTFE 仍由原有执行器处理。

## 返回引用的签名契约

调用处从签名取得返回值可以关联的输入。没有标记时，所有输入引用都可能为每个结果引用提供来源。例如 `swap(p:Duo)->Duo` 的调用方即使只读取结果的左字段，也会同时保留两个输入字段的借用。

显式标记后，`first(a:'$i32,b:$i32)->'$i32` 的返回位置只关联 `a`。调用 `first(b,a)` 后，结果延续实参 `b` 的借用。即便函数体只返回一个参数，也不会自动缩小签名指定的范围。分析器仍在每条可达返回路径上检查实际借用来源。

每个签名按首次出现顺序对槽位重编号，记录参数位置、引用深度和槽位。数组、Unit 和 Union 整体占一个位置。分析器只连接同槽位的输入和输出。契约退化逐条比较来源关系，实际来源必须是声明允许来源的子集。嵌套函数指针独立编号。

导出声明的标记随签名写入 `.sym` 并参与接口哈希。函数指针使用其签名中的契约，直接调用和间接调用都能在被调用者函数体尚未完成分析时检查借用。

## 验证

~~~powershell
cargo check --workspace --all-targets
cargo test -p mlc_semantic -p mlc_codegen --lib
cargo test --test build_pipeline --test constant_eval --test numeric_limits --test function_pointer --test lsp_cli --test resources --test union --test compound_assign --test stdlib_cli -- --test-threads=1
~~~

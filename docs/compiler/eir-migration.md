# EIR 迁移

前端从语法层的 TempExpr 构建带类型的操作数，随后把指令追加到函数的 LinearBody。语句引用表达式的指令范围、结果和源码位置，分支与循环继续由结构化语句表示。

- [构建入口](../../crates/core/src/ast/linear/build.rs) 处理普通表达式和宏展开结果。直接、间接、关联及泛型调用共享已解析的参数类型。内建和函数地址也从这里构建。
- [绑定初始化](../../crates/core/src/ast/statement/variable.rs) 将声明类型传入 EIR，保留数组元素检查、零填充、全局初始化与资源转移。显式赋值在读取完右侧之后才写入目标。
- [常量求值](../../crates/core/src/infer/constant_value.rs) 通过 materialize 求值。局部常量在 CTFE worker 中可以保留延迟状态，调用方据上下文判断是否需要即时值。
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

securer 在优化前检查资源 move 和引用返回，在优化后为除法和取余插入除零检查。整数和浮点数除数为零时触发运行时 trap。没有引用参数、引用 receiver 或分配调用的函数不能返回借用引用。

项目可以在 Project.toml 中分别控制运行时守卫和可配置的静态检查。各项默认开启。已知长度的数组下标若在编译期可确定越界，会直接报错。`ArrayBounds` 控制动态下标的运行时检查。

~~~toml
[Safe]
IntegerOverflow = true
DivisionByZero = true
ArrayBounds = true
MoveCheck = true
LifetimeCheck = true
BorrowCheck = true

[Safe.Debug]
IntegerOverflow = true

[Safe.Release]
IntegerOverflow = false
~~~

`LifetimeCheck` 检查引用是否超出来源的有效期，包括返回局部引用、向函数外写入局部引用和离开作用域后使用。`BorrowCheck` 检查活跃借用与读取、写入、移动和其他借用之间的冲突。两项可以独立关闭。

各项按字段覆盖，未指定的字段继承 `[Safe]`，统一配置中未指定的字段默认开启。`default` 和 `debug` 使用 `[Safe.Debug]`，`release` 和 `rel-with-info` 使用 `[Safe.Release]`。以命令行和目标配置选出的最终构建模式为准，单独切换优化开关不改变安全配置。上例只在发布构建中关闭整数溢出检查。

启用优化时，optimizer 在静态检查之后删除不可达语句、无副作用的未使用局部值和死指令。常量传播尚未接入。

interpreter 提供常量参数函数执行和单个 EIR 表达式折叠。函数执行只允许同模块调用和解释器支持的内建操作。构建中的原生 CTFE 仍由原有执行器处理。

## 验证

~~~powershell
cargo check --workspace --all-targets
cargo test -p mlc_core -p mlc_codegen --lib
cargo test --test build_pipeline --test constant_eval --test numeric_limits --test function_pointer --test lsp_cli --test resources --test union --test compound_assign --test stdlib_cli -- --test-threads=1
~~~

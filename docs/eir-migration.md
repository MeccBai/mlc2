# EIR 迁移

前端从语法层的 TempExpr 构建带类型的操作数，随后把指令追加到函数的 LinearBody。语句引用表达式的指令范围、结果和源码位置，分支与循环继续由结构化语句表示。

- [构建入口](../crates/core/src/ast/linear/build.rs) 处理普通表达式和宏展开结果。直接、间接、关联及泛型调用共享已解析的参数类型。内建和函数地址也从这里构建。
- [绑定初始化](../crates/core/src/ast/statement/variable.rs) 将声明类型传入 EIR，保留数组元素检查、零填充、全局初始化与资源转移。显式赋值在读取完右侧之后才写入目标。
- [常量求值](../crates/core/src/infer/constant_value.rs) 通过 materialize 求值。局部常量在 CTFE worker 中可以保留延迟状态，调用方据上下文判断是否需要即时值。
- [共享操作数](../crates/core/src/ast/operand.rs) 提供字面量、投影和中缀求值顺序。旧表达式树及 planner 已移除。

## 验证

~~~powershell
cargo check --workspace --all-targets
cargo test -p mlc_core -p mlc_codegen --lib
cargo test --test build_pipeline --test constant_eval --test numeric_limits --test function_pointer --test lsp_cli --test resources --test union --test compound_assign --test stdlib_cli -- --test-threads=1
~~~

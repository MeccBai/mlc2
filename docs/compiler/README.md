# 编译器实现

## 中间表示

| 名称 | 职责 |
| --- | --- |
| [GSIR · Generic Specification IR](../../crates/gsir/src/lib.rs) | 绑定泛型体，供定义期检查和实例化共用。依赖具体类型的操作可保留语法节点。 |
| [ELIR · Expression Linearized IR](elir-migration.md) | 线性化具体表达式，保留函数体内的语句、分支和循环结构。 |
| [MEIR · Macro Expansion IR（草案）](../../draft/meir.md) | 计划复用宏定义的展开步骤。当前宏仍在 Syntax IR 上展开。 |

## 实现文档

- [编译并行化的工程演进](parallelism-history.md)
- [CGU 提前生成与并发预算实验（已回退）](cgu-experiments.md)
- [GSIR 标准库定义期检查审计](gsir-audit.md)

- [架构审查与调整建议](architecture-review.md) · [长期设计决策](../design.md) · [标准库实现与能力缺口](stdlib.md)
- [Workspace 分层](workspace.md) · [构建流程与缓存](build_pipeline.md) · [嵌入式后端](build_pipeline.md#嵌入式构建入口)
- [词法 token](token.md) · [类型推断](type_inference.md) · [跨文件解析](core_resolution.md)
- [ELIR](elir-migration.md) · [动态分发](virtual-dispatch.md) · [Union 布局](variant-design.md) · [源码位置](source-locations.md) · [AST 测试](ast-testing.md)
- [借用分析与任务解锁](borrowing.md) · [LLVM 内存访问约定](borrowing.md#llvm-内存访问约定)
- [LSP 实现](lsp-implementation.md) · [调试信息实现](debug-info-implementation.md)
- [格式化与输出实现](formatting-implementation.md) · [源码排版待定规则](formatter-open-rules.md)
- [C 头文件解析](../../crates/ffi_parser/README.md) · [源码格式化器](../../crates/formatter/README.md)
- [工具链分发实现](distribution-implementation.md)

# Workspace 分层

| Package | 位置 | 职责 |
| --- | --- | --- |
| `mlc_manifest` | `crates/manifest` | 公共常量、目录布局、目标架构、系统、默认 ABI、triplet 和 linker |
| `mlc_syntax` | `crates/syntax` | lexer、Chumsky parser、Temp AST、共享语法定义 |
| `mlc_builtin` | `crates/builtin` | 内建模块注册、符号声明、操作权限与文档 |
| `mlc_core` | `crates/core` | 符号与类型、推断、常量语义、EIR 构建与遍历、调用图和资源析构规则 |
| `mlc_codegen` | `crates/codegen` | EIR → LLVM IR、ABI 映射与生成诊断 |
| `mlc_diagnostic` | `crates/diagnostic` | 错误、警告与源位置报告 |
| `mlc_macros` | `crates/macros` | Syntax IR 展开、元信息和静态控制流 |
| `mlc_securer` | `crates/securer` | 移动、借用、生命周期与安全检查 |
| `mlc_interpreter` | `crates/interpreter` | 有预算限制的 EIR 求值 |
| `mlc_optimizer` | `crates/optimizer` | EIR 语句和局部值消除 |
| `mlc_ctfe` | `crates/ctfe` | 宿主原生常量求值及缓存 |
| `mlc_builder` | `crates/builder` | 公共前端管线、接口摘要、构建产物、路径管理、LLVM OBJ 输出和链接 |
| `mlc_examples` | `crates/examples` | 按主题组织的内嵌示例源码、索引与文本输出 |
| `mlc_formatter` | `crates/formatter` | 固定样式格式化、注释与 token 保真 |
| `ffi_parser` | `crates/ffi_parser` | 受限 C 头文件声明 → Temp AST |
| `mlc` | 根 package 的 `src` | mlc 参数路由、mlc-build 编译构建、mlc-fmt 格式化、mlc-example 示例浏览和 mlc-lsp 语言服务 |

生产依赖没有环。core、codegen、builder 和 ffi_parser 直接依赖 manifest。
core → syntax；codegen → core / syntax；builder → core / syntax / ffi_parser；
formatter 和 ffi_parser → syntax；mlc 使用各层。
codegen 的开发依赖使用 builder 验证生成的 IR，但 codegen 的生产依赖没有 LLVM。
examples 依赖 manifest，开发依赖 syntax 验证语法。顶层 mlc 测试负责示例的编译运行验证。

根 package 输出五个可执行文件。`src/main.rs` 连接 CLI 和 dispatch，
`builder_main.rs` 连接编译 driver，`formatter_main.rs` 连接格式化和进度输出，
`example_main.rs` 连接示例浏览器与项目导出，`lsp_main.rs` 提供编辑器语言服务。
仅 mlc-build 的运行时导入表包含 LLVM-C.dll；Rust crate 拆分和运行时 DLL 加载是两件事。

现有类型的字段和语义保持不变。Operator、ValueType 和 ImportModule 由 syntax 定义，
core 在原 AST 路径重新导出，Temp 与真 AST 仍共享同一类型，并非复制两套定义。

跨 crate 不能为外部类型添加固有方法，因此后端方法通过扩展 trait 提供：

```rust
use mlc_codegen::{IrGenerator, SymbolIr};
use mlc_builder::plan::BuildPlan;
```

`llvm_func()` 属于 SymbolIr；IR 通过 IrGenerator 生成，由顶层 driver 编排
各模块、泛型实例和初始化入口。import 的递归发现与依赖校验由 BuildPlan 负责，
加载预编译产物由 builder 的 artifacts 模块负责，不再保留未实现的扩展接口。

公共常量和平台配置统一放在 `mlc_manifest`，使用方直接引用该 crate，不再通过各层重新导出。
默认目标通过 `mlc_manifest::Target::default()` 获取；架构和系统由编译期 cfg 确定，系统选择内置默认 ABI，
再正向生成 triplet、linker 和工具路径。需要跨目标时从默认配置覆盖架构、系统或 ABI。
builder 的构建脚本也正常依赖 `mlc_manifest`，不再通过路径包含其他模块的源码。
LLVM 的链接脚本仅属于 builder。原模块测试跟随模块迁移，parser 测试拆分在自己的 tests 目录。

## 验证

```powershell
cargo check --workspace
cargo test --workspace
cargo test -p mlc_syntax -p mlc_core
cargo check -p mlc_codegen
cargo run -p mlc
```

前端测试和 codegen 的普通编译检查不需要 LLVM；builder 测试、codegen 的 OBJ 验证测试和最终可执行程序需要现有 LLVM 安装。

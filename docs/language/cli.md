# CLI

CLI 由同目录的 `mlc`、`mlc-build`、`mlc-fmt`、`mlc-example` 组成，用户仍统一调用 `mlc`。
`fmt` 分发给 mlc-fmt，`example` 分发给 mlc-example，其余业务命令交给 mlc-build。`--help` 和 `--version` 不启动工作进程。

- `mlc clean` 清除所有 profile 的目标文件、链接产物和导出的 LLVM IR，保留 `mlc.deps`、语法树、前端 IR、符号、泛型和 CTFE 缓存。
- `mlc clean --all` 删除整个构建输出目录，包括上述缓存。

默认输出目录是 `build/`，
存在 Project.toml 时使用 `Project.OutputDir`；`mlc clean -o out` 可显式指定。
目录不存在视为成功，不清理安装目录中的标准库缓存。为避免误删，拒绝项目根目录、
项目外路径、文件、目录链接以及含 Project.toml 或 .git 的目录。

增量构建先比较 `mlc.deps` 记录的修改时间和文件大小。两者都相同时跳过内容读取，否则校验内容哈希。若只有时间戳变化，更新记录即可复用原产物。若外部工具修改了内容却保留相同大小和时间戳，请运行 `mlc clean --all` 后重建。

源码未变化且最终产物可复用时，构建器信任自产的对象、符号、泛型和文档文件。手动删除中间产物不会触发重建。如需恢复，可执行 `mlc clean` 后重新构建。项目或库目录新增、删除同名模块时，增量构建会重新检查受影响的导入。损坏或不兼容的项目缓存会在下次读取时自动重建，包含旧 JSON 格式的 `mlc.deps`。通过 `mlc setup` 安装的包声明若缺失或损坏，请按报错中的路径检查并运行 `mlc setup`。

`build` 和 `fmt` 在交互终端的 stderr 显示分阶段进度条，结束后输出总耗时，
失败也输出耗时。重定向或管道中不输出动态进度控制字符，保留普通结果摘要。
项目多目标构建的耗时和统计累计计算。

Build 的缓存命中率为 Cached / (Cached + Built)，包含泛型实例对象的缓存检查，
不把预编译声明算成命中；链接复用次数和声明加载数单独列出。没有完成对象缓存
检查时显示 N/A。
Fmt 不存在缓存命中率，显示实际写回与无需修改的文件数。

## 颜色与 JSON 输出

普通终端输出为成功状态、产物路径、警告和错误添加颜色。重定向时默认不输出颜色；
设置环境变量 `NO_COLOR=1` 可关闭颜色。

`--json` 是全局参数，可放在子命令之前或之后：

```powershell
mlc build main.mml --json
mlc --json build
mlc run main.mml --json
mlc fmt main.mml --json
```

该模式向 stdout 输出一个 JSON 对象，关闭进度条、耗时摘要、ANSI 颜色和源码位置的
文本渲染。词法、语法、语义错误及 warning 都进入 `diagnostics`，不再打印源码片段。
成功构建同样输出 JSON；进程退出码仍保留成功、失败或被运行程序的退出状态。

| 字段 | 内容 |
| --- | --- |
| `version` | 输出结构版本，当前为 1 |
| `command` | 子命令名称；参数解析结果使用 cli |
| `success` / `exit_code` | 是否成功及进程退出码 |
| `artifacts` | 产物列表，每项包含 kind 和 path |
| `diagnostics` | 诊断列表，每项包含 severity 和 message |
| `messages` | 其他命令结果说明 |
| `run` | run 命令的程序 stdout、stderr、exit_code；其他命令为 null |

编译管线通过统一的 `Diagnostic` / `Report` 传递诊断，保留严重程度、消息、源码
快照和字节范围。扫描、语义检查、格式化和声明导入阶段不渲染提示；最外层 CLI
统一选择文本渲染或 JSON 序列化，warning 也遵循同一路径。

源码诊断另含 `file`、`span.start`、`span.end`、`line`、`column`。
span 是从 0 开始的 UTF-8 字节范围，结束位置不包含在内；行列从 1 开始，列按 Unicode
字符计算。文件不存在、链接失败等没有源码范围的错误只提供 severity 和 message。
`run --json` 将程序输出收进 run 字段，程序输出不会混入顶层 JSON；程序返回非零值时
success 为 false，退出码保持该值。

## 格式化

```powershell
mlc fmt main.mml     # 原地格式化单个文件
mlc fmt             # 递归格式化整个项目的 .mml 源码
mlc fmt --rename    # 同时按约定整理标识符
```

不提供样式配置。项目根目录为当前目录或最近的包含 Project.toml 的父目录；
无配置时使用当前目录。跳过隐藏目录、符号链接、build、target、objects、tools、
runtimes、packages，以及项目配置的输出、缓存和库目录。静态库和动态库项目禁止格式化。
不加载 import，不要求语义分析成功。项目中任一文件存在词法或语法错误时，本次不写回任何文件。
所有输出先暂存，再逐文件原子替换；文件系统写入失败不保证整个项目回滚。
格式未改变的文件不会重写，保留时间戳。

`--rename` 按声明语法收集名称。类型、泛型参数和枚举项使用 `UpperCamelCase`，
常量使用 `SCREAMING_SNAKE_CASE`，函数、宏、字段、参数和局部变量使用 `snake_case`。
处理范围内相同拼写的标识符统一替换。模块路径和 C ABI 声明保留原拼写。
目标名称冲突或命名类别冲突时整次报错。跨文件改名使用项目模式。

```powershell
cargo build --bins
target/debug/mlc.exe --help
target/debug/mlc.exe build tests/fixtures/hello_world.mml --lib-dir lib -o build
./build/hello_world.exe
```

`mlc run` 返回被运行程序的退出码。非零退出时，stderr 会提示程序退出失败及退出码；`--json` 将提示放入 `diagnostics`，程序原始输出和退出码保留在 `run` 中。Unix 信号终止按 `128 + signal` 返回。

`std::builtin::abort()` 使用 `exit(-1)`：Windows 下退出码为 `-1`（`0xFFFFFFFF`），Unix shell 下为 `255`。

`--lib-dir lib` 用于开发仓库布局；正式安装默认使用 mlc 可执行文件旁的 lib。
项目模式读取当前目录的 Project.toml（兼容 project.toml）。
参数以 `.mml` 结尾时作为源码入口，完全忽略项目文件，仍读取 ~/.mlc/config.toml。
`-o` 是输出目录，不是可执行文件名。源码模式的输出名使用源码文件名。

```powershell
mlc build main.mml -o build  # 单文件入口，忽略项目配置
mlc build          # 构建项目中全部 target
mlc build main     # 构建项目中名为 main 的 target
mlc run main.mml    # 构建源码入口并运行
mlc run main       # 构建项目 target 并运行
mlc run            # 项目恰好只有一个 bin 时自动选择
mlc build lib.mml --type static
mlc build lib.mml --type shared
mlc example               # 交互浏览，按 G 生成同名项目
mlc example unions -o unions
mlc example driver -o demo
mlc example list          # 列出内嵌示例
mlc example hello-world   # 仅打印源码，不编译或运行
mlc example generics
mlc example ffi-resource > ffi_resource.mml
mlc run ffi_resource.mml
mlc ll main.mml             # 仅生成 LLVM IR，默认 build/ll/<mode>/<triplet>
mlc ll main.mml -o ir       # 指定 .ll 输出目录
mlc symbols packages/c_std/0.4.3/source/c_std/io.h --module c_std::io --triplet universal  # 输出同名 io.sym
mlc symbols c_api.toml -o declarations/c_api.sym
mlc symbols native.h       # 固定宽度 C 声明 → native.sym
mlc symbols native.h --module c_std::native --triplet x86_64-pc-windows-msvc
```

Windows 下，`mlc build lib.mml --type shared` 只向 DLL 导出当前项目显式声明 `export` 的函数。标准库和其他依赖可以直接从源码编译，依赖函数、内部泛型实例和初始化代码只参与链接。需要按 C 名称调用时使用 `#[c_abi]# export func`。

`run` 可以指定源码文件或 bin target。省略参数时，项目必须恰好有一个 bin，静态库和共享库不计入。构建失败时不会运行旧产物。
程序继承当前终端的输入输出和工作目录，退出码由 mlc 原样返回。
不再支持 `mlc main.mml` 形式。`ll`、`symbols` 和 `example` 命令保持独立。

示例独立维护在 `crates/examples`（`mlc_examples` crate），按主题分组，每份源码包含英文说明、运行命令和预期输出。
`mlc example driver` 展示多文件项目和逐个保存文件的命令，详见 [Driver 项目](examples.md#driver-项目)。
`mlc example macros` 展示可直接调用的宏，`mlc example type-bound-macros` 展示如何绑定宏来生成接口方法。
建议先运行 `mlc example list`，再按列表顺序学习。示例目录见 [示例指南](examples.md)。
源码编译时内嵌到 mlc-example，安装后不需要额外部署示例目录；example 命令不读取项目或全局配置。
单文件示例的源码保存为 `.mml` 后可以正常编译，普通输出使用 std::print! / std::println!；标准库示例展示 String、format! 与 Display，C 互操作单独展示。

`symbols` 将受限 `.h` 或 `Object = "None"` 的 TOML 声明转为 `.sym`。
头文件只接受完整具名 struct、函数原型和明确宽度类型（int32_t、uint8_t 等），
拒绝 int/long/char/size_t、预处理、typedef、属性、函数体和 struct 按值参数/返回。
不允许 #include，固定宽度名字由解析器直接识别。完整限制见
[C 声明使用](c_std.md)。源码不再允许无 body 的 C ABI 声明，
必须 import 符号表；带 body 的 C ABI 定义仍可导出给 C 调用。
TOML 沿用原有字段和 `$none` 表示法。
该命令不读取项目或全局配置，不编译或链接；`-o` 在此命令中表示输出文件。
普通 import 可以加载源码、`.sym` 声明或内建模块。声明 TOML 和头文件需要先转换。
旧版本生成的构建缓存需要重新生成。

Type 仅为 bin/static/shared。project target 的 Triplet、LibDirs、LibCacheDir
覆盖项目与全局配置；CLI 的 --triplet、--lib-dir、-o 优先于配置。

所有导入都依次查找项目、当前目标 triplet、通用目录和编译器内建模块。同一层内按 `LibDirs` 的配置顺序查找。例如 `LibDirs = ["a", "b"]` 时，`b/<triplet>/leaf.mml` 优先于 `a/universal/leaf.mml`。通用目录也支持直接放在库根目录的模块。项目中的 `std/atomic.mml` 可以覆盖标准库的同名模块。
可用 `--config` 指定全局配置文件。默认使用系统允许当前进程使用的全部逻辑核心。`-j N` 或 `--jobs N` 设置本次构建共享的工作线程数，N 必须为正整数。多目标构建也共用这一额度。例如 `mlc build -j 6` 允许所有目标合计使用 6 个构建工作线程，`mlc build -j 1` 串行构建。

## 链接选项

Windows 默认使用 MSVC 目标，也可用 `--triplet x86_64-pc-windows-gnu` 选择 GNU 目标。目标优先级为 CLI、target、项目、平台默认值。

用 `--linker` 或 `--archiver` 指定工具路径。`--link-arg` 直接传递链接参数。`--runtime-dir` 指向当前目标所需运行库的目录。安装要求见 [安装与分发](distribution.md)。

可执行目标需要一个无参数、返回 `i32` 或无返回值的 `main`。

## Debug and release builds

`mlc build <target>` 和 `mlc run <target>` 默认读取选中 target 的 `Profile`：

```toml
[[Project.Targets]]
Name = "app"
Entry = "src/main.mml"
Type = "bin"
Profile = "release"
```

可选值为 default/debug/release/rel-with-info。优先级：显式 CLI 模式 > target Profile >
target Mode > Project Mode > default。省略 Profile 的现有项目仍可使用 Mode；
显式 Profile="default" 也会覆盖旧 Mode。`mlc build` 构建全部 target 时分别使用各自配置。
显式 `.mml` 入口仍不读取 Project.toml。

Use `--default` (neither optimization nor debug information), `--debug` (debug information only), `--release` (optimization only), or `--rel-with-info` (both). These flags are mutually exclusive. Project and target tables accept the matching `Mode = "default"`, `"debug"`, `"release"`, or `"rel-with-info"`; explicit flags take precedence. Standalone source files ignore Project.toml. The default is no optimization and no debug information. See [basic debugging information](debug-info.md) for PDB output and stepping rules.

构建目录按模式隔离：对象为 `build/objects/<mode>/<triplet>/`，IR 为 `build/ll/<mode>/<triplet>/`，最终产物为 `build/<mode>/main.exe`（PDB 同目录）。`-o` 替换整个 build 根目录。

标准库构建模式默认随项目模式选择。可在项目或 target 设置 Std = "debug"、"release" 或 "None"，target 优先。"None" 关闭自动引入标准库。

通用固定宽度 C 声明可使用 `mlc symbols portable.h --triplet universal --module c_std::portable`，由 `mlc setup` 写入包内声明缓存。这不会放宽头文件语法限制；ABI 不同的接口仍必须绑定具体 triplet。新增常用 C API 的模块和限制见 [c_std](c_std.md)。
## Initialize a project and prepare libraries

```powershell
mlc setup                  # prepare registered Source packages for debug and release
mlc setup --release        # prepare only the release library variant
mlc setup --triplet x86_64-pc-windows-msvc

mlc init hello
cd hello
mlc build
mlc run hello
```

`init <project>` creates a new directory containing `Project.toml` and `src/main.mml` with a Hello World program. The executable target uses the directory name. Existing directories/files are never overwritten. A parent directory supplied as part of the path must already exist.

`setup` reads packages/packages.toml beneath MLC, converts all package .h/.toml declarations first, and compiles all .mml modules into each package's .compiled directory. It ignores Project.toml/user configuration and invokes no linker or archiver. --triplet and profile flags restrict preparation; setup rejects --lib-dir and -o.

Missing imports report the actual source and symbol paths searched. Missing entries, declaration inputs, Project.toml, explicit config files and native tools/libraries include their expected paths. The optional default user configuration may still be absent.

## 独占借用

移动、生命周期和借用检查始终执行。编译器会利用 `$mut T` 参数和 `mut self` 接收者的独占性进行优化。`#[atomic]#` 类型的引用和接收者不参与这项优化，普通借用检查仍然适用。

在函数执行期间，如果一块内存通过独占参数或从它派生的引用访问，并且在这次调用中被修改，就不能再通过独立来源的指针读写这块内存。例如，把 `@mut x` 传给函数后，不能在函数内用事先保存的地址重新构造引用来读取正在修改的 `x`。使用 `unsafe`、地址转换或外部代码时，调用者和实现者必须自行保证这一点，违反约定会导致未定义行为。

## 运行期保护

`Project.toml` 的 `[Safe]` 只接受 `Divide` 和 `ArrayBounds`，两项默认开启。旧项目请从所有配置段删除 `MoveCheck`、`LifetimeCheck` 和 `BorrowCheck`，即使设为 `true` 也会报错。`[Safe.Debug]` 和 `[Safe.Release]` 可分别覆盖该设置。

```toml
[Safe]
Divide = true
ArrayBounds = true
```

`ArrayBounds` 控制固定长度数组的动态下标越界保护。编译期可确定的越界始终报错。

整数 `/`、`%`、`/=`、`%=` 的除数为零，或有符号整数的最小值除以 -1、对 -1 取余时，程序向标准错误打印 `[Safe]` 和原因，随后立即终止。关闭保护后，这些运算的运行期行为未定义。浮点运算不受影响。

编译期能确定的上述错误和整数算术溢出始终报错。运行期加减乘不检查溢出。旧项目请删除 `IntegerOverflow`，并将 `DivisionByZero` 改为 `Divide`。

## 编译期求值预算

一次 CTFE 入口调用默认最多执行 3 秒。入口调用的普通辅助函数及其递归调用共享这次预算。编译和链接时间不计入预算。超时会终止本次执行，报错定位到调用位置。

编译期执行始终开启全部安全保护，项目的 `[Safe]` 选项只影响普通目标。切换项目 Profile 不改变 CTFE 的宿主执行语义。

项目构建可在 Project.toml 顶层配置秒数：

~~~toml
[CTFE]
MaxTime = 3.0
~~~

必须是有限且大于零的秒数。3.0.0 不是合法 TOML 数值。显式 .mml 入口仍遵循原规则，
忽略 Project.toml，使用默认 3 秒。LSP 不执行 CTFE，因此不消耗此预算。


## Local package installation

Declare a library target with Type = "lib" (also accepts "static" or "shared"). Library targets are defined without Entry. The compiler uses src/ when present, or the project directory otherwise.

~~~toml
[[Project.Targets]]
Name = "my_library"
Type = "lib"
Public = ["my_library::values"]
~~~

In this example, import my_library::values resolves to src/my_library/values.mml. A root module, src/my_library.mml, is optional. Public controls direct imports from outside the package. An omitted or empty Public list makes every module private, while Public = ["*"] exposes every module. Symbols still use the language’s export rules.
Run mlc install <target> from its project directory. Installation always builds first;
failed builds do not publish a package. The default representation is Source.

~~~powershell
mlc install my_library
mlc install my_library --release
mlc install my_library --package-type static
mlc install my_library --package-type shared
~~~

Packages are installed beneath $MLC/packages/<target>/<Project.Version>/source/ for Source,
or <debug|release>/<static|shared>/ for binary representations.
The installation root falls back to the compiler directory when MLC is unset.
Project.Version must be an exact major.minor.patch version. An installed representation
is immutable; publish changes with a new version. Source installations include the
package source modules and successful build artifacts in .compiled/.

The installation's packages/packages.toml records available representations, public modules, binary
triplets and transitive requirements. Source is registered once at [Packages.Source]. Each declared Debug/Release profile must contain Static or Shared; both can coexist. Default/Debug consumers use debug binaries;
Release/RelWithInfo consumers use release binaries. The Source tree is shared by all profiles. Source packages are compiled and
cached separately in $MLC/cache/artifacts/ for the consumer's triplet and chosen linkage.

~~~toml
[Project]
Name = "application"
Version = "1.0.0"
OutputDir = "build"

[[Project.Targets]]
Name = "app"
Entry = "src/main.mml"
Type = "bin"
Profile = "default"

[[Project.Targets.Requires]]
Name = "my_library"
Version = "1.5.1"
Type = "Source"
LinkType = "Shared"
~~~

Import packages by their target name. Source defaults to Static linkage when LinkType
is omitted; it also accepts Shared. Type = "Static" and Type = "Shared" select their
fixed representation and reject LinkType. Binary packages must match the target triplet.
Shared runtimes are copied beside the resulting executable. Missing versions/profiles,
conflicting requirements and dependency cycles are errors. Only direct dependencies
can be imported by a project module. Versions resolve from the local catalogue; there
is no network package download or version-range resolution.

`std`, `c_std` and `system` use the same package layout. The old installation lib/ and objects/ directories are not searched.

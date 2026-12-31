# 构建流水线（当前实现）

实际 CLI 编排已接入，命令及当前链接工具约束见 [CLI](../language/cli.md)。
本文描述 CLI 的共享线程池和可复用的底层构建接口。

构建计划在依赖图就绪后按拓扑顺序准备每个模块的 [UsingTable](core_resolution.md#using-展开表)。CLI 和 LSP 共享宏展开入口。宏查表时保留发布别名的模块身份，用于检查可见性和生成转发函数。LSP 直接用表中的最终名称查询声明类别。

宏展开时，[即时值解析器](../../crates/macros/src/resolution.rs) 沿括号和当前作用域内的常量绑定查找表达式，用已访问的名称检测循环。数组长度解析可穿过 `cast<u64>`，参数替换和字符串判断保留转换。展开节点由 `mlc_semantic` 进行语义检查。宿主常量执行由 `mlc_ctfe` 处理，包含 LLVM 生成、worker 和求值缓存。CLI 提供诊断输出、符号命名和运行库查找接口。

## 共享前端

普通构建、宿主 CTFE 和 LSP 共用 [Pipeline](../../crates/builder/src/frontend.rs)。每个编译会话持有自己的符号表和实例检查记录。模块输入与执行方式可以不同，实际产生的函数体都遵循同一套检查顺序。

1. `load` 从源码、内建声明或预编译包恢复模块，校验声明对应的目标。随后 `expand` 展开宏，索引模式只收集需要的签名和定位信息。
2. `export` 按依赖顺序发布声明、设置可见范围并安装预编译摘要。CLI 按拓扑顺序向前发布签名，同时分析当前就绪的函数体。每个模块只等待自身声明和直接依赖的接口摘要，不再等待同一深度的所有模块。缓存命中后立即恢复摘要并通知下游。
3. `analyze` 从具体函数体生成 ELIR，推导返回引用的来源，再检查全局初始化和每一个函数体。未调用的非泛型 `const func` 同样接受检查，错误定位到定义处。尚未实例化的模板保留 Syntax IR。
4. 函数和方法实例完成 ELIR 后将 `Callable` 放入当前包的完成队列。每轮 `analyze` 取出新实例，与当前模块的普通函数一起执行安全检查。调用点使用签名中的生命周期契约，递归调用无需等待其他函数体的来源分析。原始 ELIR 保留在定义模块中。
5. `finish` 处理最后一轮分析后新增的实例，包括 CTFE 显式请求的入口，返回去重后的实例身份。链接名称确定后，生成端从定义模块获取 ELIR，在副本上插入保护和执行优化。未优化构建可以逐个生成实例，优化构建先完成跨模块可达性裁剪。生成的函数文本按顺序移入 `Vec<String>`，再与声明和调试元数据拼接。

每批开始时，协调线程创建一次只读 Arena 快照。各 worker 共享快照，首次通过可变接口访问某个文件时才复制该文件的视图。本地表同时记录修改范围。每个命名 Arena 在建批时仅准备共享的 OnceLock，首次写入才创建增量表、锁和分页目录。只读查询不会触发分配。合并时仅遍历本地表，保留有实例或命名 Arena 增量的文件。并行发布的新文件仅在协调线程的本地表中可见。成功提交时先释放快照，再向原文件表提交修改并加入新文件，未修改文件保留原有函数体和初始化器。失败时丢弃整批修改并回滚类型。

CLI 按 target 估计声明预发布成本。每个工作线程提供 4 KiB 预算，线程数按至少两个计算。成本取模块内函数和接口声明（含函数体）的平均源码跨度，向上取整且至少为 384 字节。无此类声明的模块计 2 KiB。达到预算后停止追加，单个大模块可以超出预算。模块出队时按自身成本释放额度，依赖仍须等摘要提交。该预算只控制预发布范围，不参与缓存键或 CGU 分组。

增量构建可以恢复已验证模块的摘要。LSP 收集诊断和索引，不执行宿主程序。[后端准备阶段](../../crates/builder/src/elir.rs)只处理已检查的 ELIR，负责运行期保护和可选优化。普通目标在检查完成后排除 CTFE 入口。

## 编译线程栈保护

`mlc-build` 在语法解析和泛型实例化的递归入口检查当前线程的剩余栈空间。解析器按线程保存正在解析的文件路径，实例化使用当前语义分析配置中的文件名。若检测到剩余空间不足 256 KiB，首个触发保护的线程通过 CLI 输出文件名和失败阶段，随后以退出码 1 终止整个构建进程。并行目标不会继续运行。

这项保护独立于项目的 `[Safe]` 配置。它只在[检查点](../../crates/syntax/src/stack.rs)能取得剩余栈空间时生效，不处理其他阶段的系统栈溢出。LSP 和格式化器不注册构建进程的退出处理器。

## 安装布局与查找顺序

标准包从 MLC 指定的 packages/packages.toml 解析，源码在 packages/<name>/<version>/source/。
std/c_std 默认可导入，子模块相对于各包入口目录定位。平台声明位于 source/targets/<triplet>/。
旧安装目录 lib/、objects/ 不参与标准库查找。具体目录和 setup 行为见 [安装分发](../language/distribution.md)。
普通库依赖通过 Project.Targets.Requires 指定；解析检查版本、profile、表示方式、triplet、依赖环与冲突。
[模块发现](../../crates/builder/src/plan/scan.rs) 使用构建线程池的 FIFO 任务队列。Lexer 遇到顶层无条件 `import` 或 `export import` 的分号时，用 Chumsky 的路径规则确认导入路径，解析到文件后立即按规范路径去重并提交读取任务。带属性的导入在目标过滤后处理，缓存命中和预编译声明直接使用已解析的导入表。单线程使用本地队列。预取不决定模块编号、依赖边和错误顺序，正式语法树和源码顺序的深度优先遍历负责这些结果。

语法缓存未命中时，Lexer 在分词过程中记录最外层花括号对应的 Token 区间。[声明边界识别](../../crates/syntax/src/parser/boundaries.rs) 跳过这些块的内部，只在声明之间切分。[分包器](../../crates/syntax/src/parser/parallel.rs) 按 Token 数合并连续声明，以每个线程 4 包、每包目标至少 4096 个 Token 估算工作量。超大声明独立成包。少于 8192 个 Token、单线程、没有可用切点或实例调度限制并行时，按整文件解析。

各包复用构建线程池，保留原始 Span 和文件路径。解析成功后按源码顺序统一执行条件过滤和文档绑定。任一包解析失败时，整文件重新解析以生成诊断。缓存仍按文件发布，写入前在锁内复查，解析期间不持有发布锁。

加载完成后，扫描器按源码中的导入顺序深度优先建图，分配模块编号并检测依赖环。文件加载和路径解析错误也按这个顺序报告。多个模块可以共享同一份解析结果，重复 import 只保留一条依赖边。

## 三层接口

| 层 | 入口 | 职责 |
| --- | --- | --- |
| 持久化 | `mlc_syntax::serialization`、`mlc_builder::artifacts` | Temp 序列化、二进制元数据、内容哈希、发布与校验 |
| 构建计划 | `BuildPlan::discover(entry, resolver)` | 文件发现、索引图、反向依赖、环检测、依赖优先顺序 |
| 调度执行 | `schedule::build(plan, options, compile)` | 按依赖就绪顺序调度、缓存决策、失败阻断、LLVM object 输出 |

`compile` 接收 `CompileRequest`，包含当前源码节点、直接依赖的
`Artifact` 和构建选项。`CompileOutput` 包含 IR、模块初始化入口、返回借用来源和导出全局签名。
构建层在该工作线程中创建 LLVM target machine 并产生 object。
显式返回 `ir: None` 表示只发布声明，不产生 object。

CLI 在进入对象调度前统一分析模块，生成模块 IR 和实例补充 IR。调度器复用构建计划中已经校验的声明。同批模块的函数体在[独立解析上下文](core_resolution.md#并行解析和实例抢占)中并行分析。整包可达性确定后，各模块独立生成 LLVM IR，按原计划顺序汇总。链接输入的哈希也在同一线程池中计算，保留原有的输入顺序和缓存键格式。
端到端回调和 Package 跨文件生成测试见 `tests/build_pipeline.rs`。
对象调度沿用 `BuildPlan` 的依赖图，每个节点有两个只写一次的槽位。

- `Nextable` 表示依赖信息已确定。源码模块在符号摘要和泛型指纹确定后、LLVM 生成对象前发布。命中缓存和预编译声明通过校验后直接发布。编译回调的 `CompileRequest.dependencies` 借用直接依赖的模块名和指纹，不持有上游产物或路径。内建模块参与调度计数，不生成依赖产物。
- `Linkable` 记录节点最终的 `NodeResult`。当所有任务结束且没有失败或阻断时，才允许使用报告中的对象列表进行链接。

每个节点的原子计数初值为 `requires.len()`。发布依赖信息后沿 `supers` 递减使用者的计数，只有将计数从 1 减到 0 的线程负责入队。元数据生成失败会阻断依赖它的节点。发布元数据后的 LLVM 或文件写入失败会阻止本次链接，已经释放的下游可以完成并保留有效缓存。进度回调仍按最终结果触发。

每次 CLI 构建创建一个 Rayon 线程池。默认线程数取 `available_parallelism()`，显式 `-j N` 统一控制项目目标、函数体解析、泛型实例化、ELIR 安全检查与优化、LLVM IR 生成和对象生成。共享安装缓存的源码包按序准备，递归构建复用同一个池。随后各目标通过工作窃取动态分配线程，目标之间没有固定份额。

可选环境变量 `MLC_IO_JOBS` 接受正整数，限制同一编译进程中并发发布模块产物的工作线程数。默认不额外限制。等待名额的线程休眠，名额在发布结束或出错后归还。该限制不改变 `-j`，不覆盖语法缓存、LLVM 生成、缓存读取和最终链接。启用 `MLC_TIMINGS=1` 后，可用 `io_wait` 观察重编模块等待发布的时间。

单个函数内部按顺序处理。不同函数的 ELIR 安全检查可以并行，汇总失败后统一补充实例化调用位置并排序。运行时保护插入和函数内优化也按函数并行，整包可达性分析仍然统一执行。

[LLVM IR 生成器](../../crates/codegen/src/batch.rs) 分批并行生成指令，按输入顺序为字符串常量去重和编号，再并行生成函数文本。模块按原顺序合并声明、调试信息和函数体。`-j 1`、单函数批次和解析工作线程中的嵌套宿主编译均使用串行路径。

对象依赖图只提交已就绪的节点。最后一个前驱发布依赖信息后直接提交后继，空闲线程可以执行其他目标的工作。`-j 1` 在唯一工作线程上按拓扑顺序编译对象。完整命中 `mlc.deps` 时跳过整个对象调度阶段。

## 一次性构建

`mlc build --instant` 和 `mlc run --instant` 适用于本机可执行目标。每次重新发现源码、运行前端并链接，不读取或更新项目的 `mlc.deps`、语法快照、前端快照及模块缓存。临时目录持有本次构建的对象和 CTFE 中间文件，构建结束后清理。预编译依赖及工具链仍作为输入使用。替换可执行文件前使原链接记录失效，防止后续普通构建复用错误的输出。调试模式仍按模块生成调试信息。

## 项目代码生成单元

Default 和 Release 可执行目标将项目源模块按目录、文件路径和 LLVM IR 字节数分组。每组目标为 500 KiB，低于 250 KiB 的目录尾组向父目录合并，根目录允许不足下限。单模块超过 750 KiB 时不与其他模块合并。已有分组记录在 `mlc.deps` 中，成员仍齐全且合计不超过 750 KiB 时优先复用。

同一组的模块各自发布依赖摘要。组内任一构建键变化时，使用本次前端输出和已有前端快照中的模块 IR，重新构造整组 LLVM Module。没有额外的 `.ir` 文件。组内最后一个成员成功后立即调度该组，无需等待其他组。失败或被阻塞的成员阻止本组发布。各组并行生成目标文件，链接时每组只传入一次。组失效会让组内所有成员记作未命中，跨组仍按模块接口和泛型哈希传播。

语法快照和分组产物使用同一个有界写入队列。发现阶段提交已编码的语法快照，链接前等待分组产物发布完成。依赖快照准备与链接可并行执行。链接成功且语法快照写入完成后，校验文件状态并提交 `mlc.deps`。构建提前退出也会等待已提交的写入结束。

项目私有的 `.cgu/` 目录以成员名列表的哈希命名产物。每组包含目标文件、带校验和及末尾索引的 `.sym`、可选的 `.mg` 和 `.mdoc`。索引记录每个模块的各段范围及整组产物哈希。先发布对象和可选数据，最后替换索引。分发或独立导入使用常规单模块产物。库目标、调试构建、携带 CTFE 宿主产物的模块及外部依赖保持独立，补充实例对象也保持独立。

## 产物与缓存

项目对象位于 build/objects/<profile>/<triplet>/；标准包缓存位于自身 source/.compiled/objects/<profile>/<triplet>/，
头文件和 TOML 声明转换到 source/.compiled/declarations/<triplet>/。写入失败时可以使用项目内缓存，
不会搜索旧安装对象目录。普通 Source 包的独立原生库缓存位于 MLC/cache/artifacts/。

- `.sym`：MessagePack 二进制，保存版本、模块名、源文件路径、目标、构建键、依赖指纹和声明。
- `.obj` / `.o` 按目标平台选择后缀，内容由模块构建模式决定。
- `.mg` 只保存需要在下游展开的实现，采用带版本头的 MessagePack 编码。

[模板分包](../../crates/builder/src/artifacts/templates.rs) 将普通泛型函数、泛型 `const func`、泛型方法及泛型所属类型的方法体写入 `.mg`，宏函数还会写入 `pre` 和宏体。没有这些实现时无需生成 `.mg`。普通函数和非泛型 `const func` 的函数体均不进入模板包。

声明、类型、私有辅助函数签名、全局变量和 UsingTable 由 `.sym` 保存。读取时通过声明名称的源文件偏移把实现接回对应签名，校验合并后的模板语义哈希。偏移只用于复原，源码位置变化不影响语义哈希。模板哈希仍追踪私有签名和模板用到的别名。恢复的私有声明只在所属模块可见。

序列化保留 Span 和现有类型字段，不持久化运行期 arena index 或 Arc。
二进制文件带有 magic 和版本头；旧格式构建缓存需要重新生成。
手写 C 声明仍可维护为 TOML，通过 `mlc symbols io.toml` 生成 `io.sym` 后导入。
也支持 `mlc symbols native.h`：受限固定宽度 C 声明由 ffi_parser 处理，生成
Object=None 符号表；默认目标为宿主 triplet，ABI 一致的通用接口可显式选择
`--triplet universal`。普通源码不允许无 body 的 C ABI 声明。
普通 import 不直接读取 TOML 或 `.h`；Project.toml 和全局配置格式不变。
TOML 没有 null：编译器生成格式用保留表 `{ "$none" = true }`
表示 `None` 和 unit 值；因此这不是最终面向人工编写的精简 C FFI 格式。

缓存键包含源文件哈希、目标 triplet、调用方提供的 compiler_id、
compiler_options 和依赖指纹。调用方必须让 compiler_id 对编译器语义变化
敏感，并在 compiler_options 中完整记录影响编译的设置。

普通函数体变化只使自身重编译。公开声明或泛型闭包变化会向使用者传播。
[Syntax IR Visitor](../../crates/syntax/src/parser/visit.rs) 遍历声明和模板中的路径，进入和退出泛型作用域时记录参数遮蔽关系。
例如 `export func<T> id(x:T)->T` 中的 `T` 由函数声明，修改模块内的同名私有别名不会改变这个签名的哈希。
Builder 通过[路径访问器](../../crates/builder/src/artifacts/using.rs)收集接口和模板各自依赖的别名，并识别多段路径。
存在接力导出、多段路径或模板时，接口哈希保守地包含依赖指纹，避免遗漏间接布局变化。这可能产生额外的传递性重编译。
Span 不参与语义哈希，但源文件任何变化都会改变自己的 FileHash。
CLI 不再把整个计划的 IR 指纹混入所有文件的 compiler_options；每个源码节点
仅记录自身 IR 指纹，作为文件 ID 和降低结果变化的安全兜底。它不会直接污染其他节点。
缓存检查仍按依赖顺序推进：自身源码、自身 IR 或直接依赖的符号/泛型哈希变化才重编。
前端按模块复用 LLVM IR。上次构建有泛型实例且本次部分命中缓存时，前端会重新分析函数体以收集实例请求。接口稳定的调用方仍可复用 IR。

泛型实例 OBJ 按其 IR、triplet 和编译器版本独立复用。最终链接产物按所有 OBJ 内容、
链接工具及参数和搜索环境检查缓存，输出文件也校验实际内容；变化时仅重新链接。
额外 link-arg 可能引用未跟踪的库或脚本，存在这些参数时保守地每次重新链接。
缓存标记保存在产物旁的 `.cache` 文件，损坏或丢失会自动重新生成。

缓存和产物兼容性统一由 `mlc_manifest::BUILD_NUMBER` 决定，不使用 Cargo 版本号。
历史名称 `FORMAT_VERSION` / `FormatVersion` 仅作为该 build 号的常量别名和序列化字段名，
没有独立的版本计数器。修改编译语义或序列化布局时递增 build 号，并重新生成 `.sym` / `.mg`。
`Object` 表示 `Source`、`None` 或 `Only` 模式，
object 文件名独立记录在 `ObjectFile`。`Source` 校验源文件、声明、object、
模板文件和模板语义哈希；`Only` 不需要源文件，仅校验模板哈希；
`None` 仅声明，不校验任何哈希，也不携带 object 或模板。
跳过哈希校验不跳过格式版本、引用路径和文件存在性检查。
依赖指纹从实际声明计算；object 的运行期内容哈希用于链接增量判断，
即使 `Only` 不校验记录的 ObjectHash，也不会漏掉二进制变化。
源文件缓存损坏会视为 cache miss；只有预编译声明的损坏会报告节点失败。
常规模块的 LLVM 工作线程按目标和构建模式复用最近一次创建的 TargetMachine，每次编译使用独立的 LLVM 上下文。LLVM 在内存中输出原生对象或 Full LTO bitcode，工作线程直接使用该缓冲区计算哈希和发布对象。目录可写性仅在本次构建内复用，实际发布失败仍按候选目录回退。

object 和模板先写入，manifest 最后原子替换。可重建的工作缓存不逐文件强制刷盘。当前构建从已发布的内存数据构造 Artifact，后续从磁盘加载仍按上述规则校验。不再被引用的旧产物暂不清理。

Release 链接按内置源码模块的实际构建模式区分 bitcode 与原生对象，包含命中缓存的模块。外部对象和预编译声明仍检查文件头。

`BuildReport.link_key` 包含 object 内容哈希：即使普通函数体变化未改变
声明哈希，也可以触发后续重链接。`build()` 本身暂不执行入口包装或链接。

## 路径配置

`PathResolver::load(executable, project_root, target_name)` 默认读取
`~/.mlc/config.toml` 和项目 `Project.toml`（兼容 `project.toml`）。
`Triplet`、`LibDirs` 和 `LibCacheDir` 分别按 target → project → global/default
选择；triplet 不从全局配置读取，未指定时使用编译器宿主 triplet。
配置的库根目录和缓存根目录均自动追加 `<triplet>`。
同一级 `LibDirs` 数组按顺序查找，显式配置替换下一级目录列表。
优先查项目根目录、入口目录及项目内导入者所在目录，再跨库查当前目标目录和包的 `source/targets/<triplet>`，随后查 `LibDirs` 下的 `universal`、库根目录和包的通用源码，最后回退到内建模块。
标准库通过注册表定位，各包内的 C 声明由 setup 预处理；实际实现和链接库由目标 C 运行时提供。
项目配置的相对路径基于项目根目录，全局配置的相对路径基于配置文件目录。

全局配置示例：

```toml
LibDirs = ["D:/extra/sources"]
LibCacheDir = "D:/mlc/cache"
```

项目配置可在 `[Project]` 或 `[[Project.Targets]]` 内设置：

```toml
Triplet = "x86_64-pc-windows-msvc"
LibDirs = ["vendor/lib"]
LibCacheDir = "build/lib-cache"
```

未配置 `LibCacheDir` 时优先原地写库缓存；配置后优先写入指定缓存目录。
`BuildPlan::discover_with_paths()` 固定产物位置，`BuildOptions.target` 必须与
resolver 的 triplet 一致。写入探测或实际发布失败会尝试回退，警告收集到
`BuildReport.warnings`；所有位置都失败时正常返回节点错误。

## Core 接入与入口编排边界

Core 已通过 ResolveContext 接通 path、resolve_type、跨 arena 类型操作和
函数、接口、unit 的泛型实例化。调用方通过 `package.set_imports()`
给出允许搜索的依赖 FileId，构造 AST 时必须传入模块的 `UsingTable`，再调用 AST 的 export/analysis。
没有别名的模块传空表。Core 不在声明收集阶段重新展开别名。
具体可见性、inner 访问和实例归属规则见 [Core 跨文件解析](core_resolution.md)。

前端从构建计划读取便携声明及模板，分配文件身份，设置各文件的 import 范围。依赖产物中的 Syntax IR 在当前 Package 内重新解析，索引只在当前编译会话内有效。导出的全局变量按解析后的类型参与接口指纹，常量还包含求值结果。
这个编排入口和最终链接没有在这里替代调用方实现。

运行期 arena 文件身份不能直接持久化为外部符号。当前 CLI 的全局初始化符号
按完整模块名稳定编码，不依赖临时文件编号；自身 IR 指纹也参与对象缓存校验。

## 验证

```text
cargo test --workspace
cargo test --test hello_world -- --nocapture
cargo test --test build_pipeline
```

覆盖 Temp 往返、源码到 object、增量缓存、损坏恢复、模板变化、
传递依赖变化、独立任务失败隔离、目录优先级、重复依赖和环检测。

Windows 的 `hello_world` 测试由测试 helper 从声明输入建立隔离安装目录，
编译 `tests/fixtures/hello_world.mml`：构造 i8 数组、手动将最后一项写为 0，
将第一项的引用传给 printf。MLC/LLVM 生成 object 后，使用 PATH 中的
MSVC/UCRT `lld-link` 直接链接，复用 CLI 参数表和库路径发现逻辑。
可用 `MLC_TEST_LLD_LINK` 指定链接器；仅 C 插桩夹具通过 clang-cl /c 编译，
可用 `MLC_TEST_CLANG_CL` 指定 C 编译器，不再使用 Clang 作为链接驱动。
测试 CRT 优先使用 `MLC_TEST_RUNTIME_DIR`，其次测试程序安装目录或 PATH 中
MLC 安装的 runtimes/<triplet>，最后使用现有 MSVC/SDK 自动发现。
运行结果必须为退出码 0、stdout `Hello World!\r\n`、stderr 为空。
该测试不跳过缺失工具，也不替代正式的入口/链接参数编排。

## 生成产物与首次检出

Git 保存标准库的 `.mml`、声明 `.toml` 和受限 `.h` 输入；`.sym`、`.obj`、`.mg` 都是生成产物，不提交到仓库。
测试 helper 会自动生成隔离声明。手动运行示例前，可使用打包脚本建立完整安装：

```powershell
cargo build --bins
$env:MLC = (Get-Location).Path
./target/debug/mlc.exe setup
```

setup 转换注册包中的所有声明输入，并预编译所有源码模块。工具及运行库配置见 [安装分发](../language/distribution.md)。
标准库 `.mml` 的对象文件与模板缓存由正常构建按需生成。

标准库预编译分为 debug 和 release 两档。项目或目标可用 `Std` 显式选择 `"debug"`、`"release"` 或 `"None"`。省略时 default 和 debug 选用 debug，release 和 rel-with-info 选用 release。

## CLI 构建后端

### 嵌入式构建入口

[CLI 分发](../../src/driver.rs)读取项目的 `Embedded`，进入[固件构建](../../src/driver/embedded.rs)。[板级配置](../../src/driver/embedded/board.rs)解析内存区域和 IRQ 编号，生成向量表、链接脚本与复位入口。[复位代码](../../src/driver/embedded/reset.ll)完成数据复制和清零，随后接入模块初始化与 `main`。项目配置见[嵌入式开发](../language/embedded.md)。

### Release 与 Full LTO

[对象发射](../../crates/builder/src/llvm/emit.rs)先设置目标和数据布局，验证 IR，再按模块的实际模式选择管线。

| 模式 | 模块处理 | 写入对象文件的内容 |
|---|---|---|
| default、debug | 直接生成机器码 | 原生对象 |
| rel-with-info | `default<O3>` | 带调试信息的原生对象 |
| release | `lto-pre-link<O3>` | LLVM Bitcode |

普通模块、补充实例模块和编译器生成的嵌入式启动模块共用这条输出路径。CTFE 与 Driver 的宿主执行独立于目标构建。静态库由 llvm-ar 归档，保留 Bitcode，直到最终链接。

Release 最终链接时，LLD 合并 Bitcode 并执行 Full LTO。部分间接调用到这个阶段后期才能确定目标，因此再执行一轮 `cgscc(inline)`，随后用 `instcombine`、`simplifycfg` 和 `globaldce` 清理内联后的指令、分支和无用定义。LLVM 按通用成本模型选择内联点。

Windows 的 MSVC 和 GNU 链接入口都通过 COFF LLD 的 `/lldemit:llvm` 输出优化后的模块。编译器追加上述优化并生成原生对象，第二次链接用它替换直接传入的 Bitcode，保留原生对象、归档和导入库。嵌入式 ELF 通过 `--lto-newpm-passes` 在一次链接中执行相同的优化序列，并传递目标 CPU。对象、补充模块、包和最终链接缓存记录管线版本。

Cortex-M 启动代码通过 `@llvm.used` 保留硬件读取的中断向量表。链接脚本的 `KEEP(*(.isr_vector))` 只在链接器清理节时生效，无法恢复被 LTO 提前删除的表。

### 当前链接工具

编译使用 MLC 前端与 llvm-sys，链接直接调用 LLD，不再调用 clang 驱动。
`src/driver/link/targets.rs` 为每个支持的 triplet 绑定 linker 和有序参数表。
Windows 默认使用 `x86_64-pc-windows-msvc` 和安装目录 tools 下的 `lld-link.exe`。
显式选择 GNU 目标时仍使用 `ld.lld.exe` 和匹配的 MinGW 运行库；其他 triplet
在补齐参数表及运行库前会明确报错。
`--linker` 覆盖链接器路径，`--link-arg` 直接传递原生链接参数（不使用 `-Wl,`）。
`--runtime-dir` 覆盖当前目标的运行库目录（直接指向含 `.lib` 或 CRT 对象的目录，
不再追加 triplet）；链接与运行库内容缓存校验均使用此目录。
仓库开发测试可指定 `--linker tools/lld-link.exe --runtime-dir runtimes/x86_64-pc-windows-msvc`。
静态库使用 tools/llvm-ar，支持 `--archiver`。工具通过进程参数数组调用，不经过 shell。

安装布局：

```text
mlc.exe
mlc-build.exe
mlc-fmt.exe
mlc-example.exe
mlc-lsp.exe
LLVM-C.dll
tools/
  ld.lld.exe
  lld-link.exe
  llvm-ar.exe
packages/packages.toml                # 安装包注册表
packages/                    # 版本化的源码、静态库、动态库
runtimes/
  x86_64-pc-windows-msvc/
    msvcrt.lib, vcruntime.lib, ucrt.lib, kernel32.lib
    legacy_stdio_definitions.lib, oldnames.lib
  x86_64-pc-windows-gnu/
    crt2.o, dllcrt2.o, crtbegin.o, crtend.o
    libmingw32.a, libmingwex.a, libmoldname.a, libmsvcrt.a
    libclang_rt.builtins-x86_64.a
    libkernel32.a, libadvapi32.a, libshell32.a, libuser32.a
```

LLVM-C.dll 放在 mlc.exe 旁边；链接库优先使用安装目录 runtimes。
MSVC 缺库时还会查询 LIB、Build Tools 和 Windows SDK；完整随包库不要求系统 SDK。
当前参数表不添加 libunwind 或 C++ 运行库，暂不支持异常展开。
MSVC EXE 使用 /subsystem:console，DLL 使用 /dll；GNU EXE 使用 crt2.o，
DLL 使用 dllcrt2.o 和 --shared。两种配置均保留 CRT 初始化。
链接缓存包含目标 runtimes 目录内文件内容，更新运行库会触发重新链接。

默认 triplet 跟随编译器自身的平台与架构，Windows 使用 `<arch>-pc-windows-msvc`。
优先级为 CLI `--triplet` > 项目选中 target 的 Triplet > 项目 Triplet > 系统默认。
目标选择不代表已配置该目标的原生链接参数表。

bin 入口要求 main 无参数，返回 i32 或 void。
shared 和 static 均支持全局运行期初始化。

每个编译模块生成唯一的 C ABI `void global_init(void)` 入口，实际符号名记录在
该模块 `.sym` 元数据的 `Config.GlobalInit`。符号名由完整模块名编码生成，稳定且不依赖
临时文件编号。入口持有私有 bool：已完成则直接返回，否则先调用依赖入口，
再按声明顺序执行本模块的动态初始化，最后设置完成标记。

Core 用 Active 状态检测同文件的全局初值依赖环。可完整求值的初值直接写入 LLVM 全局存储，包含可求值的 const func 调用。全局 val 始终私有，其初值不参与其他全局声明的求值。混合聚合整体进入动态 ELIR。没有动态赋值时省略文件初始化函数，保留模块入口来串联依赖。

`global_initializer` 在优化前复用 const 检查的 ELIR 全局读取和调用遍历。从动态初值与导出函数、Interface 建立调用关系，将全局 val 读取和间接调用沿反向边传播到调用者，递归环内的结果保持一致。具体泛型实例按需检查。局部变量、按值参数及被覆盖目标可能触发的资源释放函数也纳入调用链。缺少函数体和 Pure 摘要的普通调用按 Impure 处理。导出符号的 Pure 结果进入 `.sym` 及接口哈希，增量缓存恢复相同信息。

可执行程序调用根初始化入口。共享库通过 LLVM 全局构造器在加载时运行初始化。Windows DLL 仅导出当前项目显式导出的函数，初始化入口、依赖和实例只参与链接。

静态库不注册自动构造器。MLC 导入预编译模块时通过 `GlobalInit` 接入初始化依赖链。外部调用方须在使用静态库前调用根初始化入口。该入口引用依赖和自身初始化函数，链接器据此从归档中提取对象。

初始化按启动阶段同步串行约定执行，不使用 atomic，也不保证并发调用安全。
BuildPlan 已拒绝循环依赖，所以只需完成标记，不需要“初始化中”状态。
链接和归档先写到输出目录内的暂存目录，成功后在同一卷上直接重命名，逐个替换最终产物。Windows 启动链接器或归档器遇到错误 206 时会把参数写入临时响应文件并用 `@link.rsp` 重试。已启动的工具报错时直接返回诊断。

### 编排和缓存边界

运行 `./scripts/deploy.ps1 -Profile debug` 或 `-Profile release` 构建并部署到 `$env:MLC`；`-SkipBuild` 使用已有产物。安装布局见 [安装分发](../language/distribution.md)。标准库与普通库统一放入版本化的 packages 目录。

函数体在解析 worker 中生成 ELIR，合并和检查后由同一线程池生成 LLVM IR。构建调度器
调度各源码的 LLVM object 生成和缓存发布。声明文件仅 export，不生成空函数体。

只读取值的算术和比较可以直接使用标量字面量。后端据此省略可证明多余的整数除法保护。
除数未知时仍按安全配置检查，取地址和 ABI 传参继续遵守原有存储规则。

Default 可执行目标中，项目模块的 LLVM IR 达到 1 MiB 时尝试按函数大小均衡分片，
最多 32 片。分片布局与线程数无关，独立 LLVM 上下文和目标机器由同一线程池调度，
并发度由 `-j` 控制。首片使用模块对象缓存，其他片位于 `.cgu`，作为独立链接输入校验。
内部存储与直接使用者留在首片。无法安全拆分的模块保持完整，库、调试和 Full LTO 路径不变。
所有新泛型实例集中生成到一个补充 object，避免多文件重复定义。
普通 MML 函数的链接名按模块限定。`ffi` 导入和 `c_abi` 定义都保留 C 符号原名。

每个源码节点按自身源码、IR 和直接依赖的符号/泛型指纹检查 object 缓存。

若宏系统确认整个目标无需改写语法，前端直接复用输入指纹。增量加载未受影响的模块时，从语法缓存提取声明并恢复接口摘要，省去普通函数体的复制。泛型模板仍可供新调用方实例化。全局初始化和可能受上游摘要变化影响的模块保留完整输入。声明索引在本次编译的符号表中重新建立。

需要宏展开时，[展开缓存](../../src/driver/frontend/expansion.rs) 校验当前模块输入、定义环境和展开编号。命中时一同恢复跨模块注入的类型检查模板和 CTFE 诊断入口。LSP 仍执行索引所需的展开。

CLI 前端通过 [LazyExecutor](../../crates/ctfe/src/lazy.rs) 共享冻结的构建计划。首次原生 CTFE 请求或库打包需要宿主对象时才加载宿主模块。跨目标编译此时才按宿主条件重新筛选源码。各工作线程通过 `OnceLock` 共享初始化结果。宿主展开沿用已冻结的 Driver 注入结果。

宿主 CTFE 对象使用独立的指纹，包含编译器、宿主平台、模块依赖和实例参数。源码包可以按该指纹复用 `setup` 发布的宿主对象。更新或修复 `.ctfe` 时单独更新符号文件中的内容哈希，目标对象仍可命中。普通可执行文件构建保留已有的宿主产物。

宏展开生成的类型检查模板在定义模块中解析和实例化。模板就绪后，调用方将已检查的语句直接嵌入当前作用域，再执行 ELIR 降低和所有权检查。模板本身不作为运行时函数发布，也不进入共享包的接口指纹。CTFE 诊断入口独立保留。

导出宏和导出泛型采用相同的保守可达性规则。优化时保留定义模块的全部普通函数，确保将来展开的宏仍能调用私有函数。仅含私有宏的模块不会因此扩大保留范围。

`mlc clean` 保留项目的前端和 CTFE 缓存。`mlc clean --all` 删除整个项目构建目录。下一次构建需要重新发现依赖、分析项目、收集实例和执行尚未缓存的常量调用。对象命中率仅统计目标对象阶段。
普通函数体修改通常只重编自身；公开声明或泛型闭包变化可保守地链式传播。
完整命中 `mlc.deps` 时直接复用上次构建。部分命中时，前端按模块复用 IR。为了收集泛型实例，可能仍需重新分析函数体。
链接阶段复用对象调度器提供的模块对象哈希，并将实际链接顺序纳入链接键。单独核对补充对象、外部库和工具。即使源码已改，只要某个链接输入的路径、修改时间和大小与上次构建一致，就复用 `mlc.deps` 中该文件的内容哈希。其他文件重新计算哈希，再决定是否调用链接器。

#### 依赖快照

`mlc.deps` 的前 8 字节为 `MLCDEPS1`，之后 4 字节为小端构建号，剩余部分为 MessagePack。各目标和 profile 共用一个索引。构建号变化会使旧快照失效。

1. 源码模块只检查源文件。声明模块检查输入符号文件及其依赖的外部文件。最终产物和独立链接输入仍按时间戳、大小和内容哈希检查。仅时间戳改变时通过哈希确认内容，更新记录并复用产物。
2. 项目、库和包按 import 的候选父目录分组。目录变化时重新检查相关绑定，包括之前回退到内建模块的导入。已选中的文件仍参加文件检查。
3. 部分命中时恢复有序的直接依赖、再导出和已有路径绑定。修改过的模块从语法树提取 import，新增或失效的边才触发路径解析。从入口遍历可达节点，重建反向边、检查环并生成拓扑序。前端和宏展开仍会加载可达模块的源码与语法树。
4. 复用已验证模块的产物记录，重新采集重编或产物失效的模块。成功链接或复用链接结果后，加锁合并目标快照并原子替换整个索引。

设置 `$env:MLC_TIMINGS = "1"` 可向 stderr 输出阶段耗时。前端计时包含 CTFE，多个对象任务可能并行执行，分项不能直接相加。

| 计时项 | 范围 |
| --- | --- |
| `fingerprints.source` | 按模块并行计算独立输入指纹，包含驱动生成内容或声明文件 |
| `fingerprints.dependencies` | 按拓扑顺序组合依赖指纹、判定脏节点并更新接口哈希 |
| `frontend.declaration_prepare` | 生成各模块的配置、可见导入集合和初始 AST，按计划顺序收集并行结果 |
| `frontend.snapshot_write` | 后台序列化及写入前端快照，和对象构建重叠。与语法缓存共用发布队列，在提交依赖快照前等待完成 |
| `build.supplement_object` | 实例和启动代码的独立对象缓存检查及生成，和模块对象并行，计入 `build.object_graph` |
| `frontend.declaration_publish` | 首批和后续各批声明发布的累计耗时，可与函数分析重叠 |
| `instances.worker_batch`、`instances.seed_fork` | 建立批次、为重叠发布创建只读种子视图 |
| `instances.worker_start`、`instances.fork`、`instances.analyze` | 从种子就绪到最后完成的 worker 开始派生视图的间隔、该 worker 派生视图和分析任务的耗时。间隔内其他线程可能正在工作 |
| `instances.parallel_finish` | 最后一个 worker 完成后到并行区退出，含可能未完成的声明发布、汇合及种子释放 |
| `instances.join_worker` | 顺序合并各 worker 本地实例和收集结果 |
| `instances.drop_worker` | 合并后单独释放 worker 视图的时间 |
| `instances.commit_workers`、`instances.rollback` | 成功提交或失败回滚的调用耗时，每轮只输出一项，不含后续串行重试 |
| `instances.fork_sum`、`instances.analyze_sum` | 各 worker 耗时之和，包含并行重叠，不计入墙钟分项 |
| `instances.batch_tail` | 每次并行分析中最早与最晚完成的工作线程的时间差，不含协调线程提交，不能等同于可节省的时间 |
| `frontend.summary_extract` | 各批接口摘要提取的累计耗时，摘要按原顺序提交 |
| `frontend.link_names` | 并行生成模块链接名称、顺序检查冲突并安装映射 |
| `frontend.module_prepare` | 缓存 IR 取用、模块初始化名称、函数分类和入口检查 |
| `fingerprints.ir` | CGU 分割后，常规模块实际交给后端的 IR 指纹计算 |
| `build.ir_to_object_request` | 全部模块和补充 IR 就绪至首次常规模块编译回调的间隔，包含前端缓存保存和对象准备，未触发回调时不输出 |

普通 Hello World 推荐 `import std;` 后调用 `std::println!("Hello World!");`。
C 字符串互操作测试另外使用显式固定长度数组：

```text
var text:[i8:14] = "Hello World!\n";
text[13] = 0;
```

字符串按 UTF-8 字节写入，容量不得小于字节数；多余空间清零。
字符串本身不会额外添加 NUL，作为 C 字符串使用时仍应预留终止位置。

```powershell
cargo test --test cli
cargo test --test cli -- --ignored # 配齐同目录 LLD 与 MSVC CRT/SDK 后
cargo test --test hello_world
```

CLI 执行测试保留完整构建、运行与缓存断言，目前显式标为 ignored，等待
MSVC 链接环境配置完成；Windows 运行测试也统一生成 MSVC 对象并直接调用 lld-link。

### 宿主 Worker 池

[mlc_host](../../crates/host/src/lib.rs) 在编译进程内按需启动子进程，并发上限取宿主可用并行度。每个请求独占一个 Worker，执行成功后进程返回空闲池。协议通过标准输入输出交换带长度和类型的二进制帧，打印帧和结果帧独立传输。每次调用重置 64 KiB 打印预算。超时、异常退出或协议中断时会终止并回收该 Worker，保留已收到的输出，后续请求按需补充进程。

[宿主执行通道](../../crates/ctfe/src/worker.rs) 使用小端 u32 长度、二进制请求头和原始参数字节。头部提供规范化库路径、入口名和宿主临时缓冲区大小。Worker 按路径复用动态库，每次调用独立分配对齐的参数及临时缓冲区。入口接收参数长度、日志回调、结果写入回调和调用上下文。回调同步复制数据，指针仅在宿主进程内有效。这个通道可供 [Driver](driver.md) 复用。

[CTFE 结果编码](../../crates/ctfe/src/result.rs) 由编译器根据宿主布局生成。标量按宿主字节序传输，字符串传 u64 字节数和 UTF-8 内容，数组和聚合按元素或字段顺序写出，跳过填充。调用端按宿主布局解码并核对目标签名。结果损坏仅重试一次，执行错误和超时直接报告。

### CTFE 泛型实例与类型契约

[CtfeInstance](../../crates/context/src/constant_eval/instance.rs) 保存模板名、结构化类型实参和常量泛型实参。参数节点使用中性位置，调用点和目标会话的 arena 索引不参与宿主实例身份。宿主发布声明、分析依赖后，在模板定义模块调用普通的显式泛型实例化流程。返回的函数索引直接选定入口，`Pipeline::finish` 检查新实例。整个过程无需生成或重新解析包装函数源码。

[签名契约](../../crates/ctfe/src/contract.rs) 从语义函数签名生成，独立于 [ABI 布局](../../crates/ctfe/src/layout.rs)。调用方在打包参数、链接和复用求值结果之前，检查宿主入口的参数及返回类型。检查保留限定符和具名类型身份，递归比较数组长度、元素类型、Unit 有序字段、Enum 底层及所有变体名和值。宿主指针宽度、字段偏移和对齐不参与比较。磁盘结果不符合声明时放弃复用，Worker 新结果通过验证才写入缓存。

### CTFE 缓存

CTFE 只使用宿主布局和 ABI。编译时固定开启 ELIR 优化、LLVM O3、整数除法 UB 防护和数组边界检查，关闭调试信息。`is_debug()` 恒为 false。普通目标对象不包含 CTFE 入口，宿主链接器也不读取目标对象。

宿主缓存位于 `build/ctfe/<host-triplet>/`，指定 `-o custom` 时改用 `custom/ctfe/`。不同目标配置可复用相同宿主实现。

- `objects/<实现哈希>.ctfe` 保存宿主对象、入口语义签名、宿主 ABI 和依赖列表。库分发时把对应文件放在模块的 `.sym` 旁，摘要记录文件哈希。没有兼容宿主实现的二进制包无法执行相应入口。
- `modules/<实现哈希>/` 保存链接输入和动态库。非泛型入口共用模块动态库。泛型实例按具体类型和常量泛型实参独立准备。
- `<调用哈希>/` 保存原始结果 `result.bin`、日志 `worker.log` 和校验记录 `cache.toml`。旧 JSON 结果不参与命中，缺失或损坏时重新执行。普通实参仅影响调用哈希。旧入口 ABI 的无源码包需要由提供方重新构建。

[宿主编译](../../crates/ctfe/src/host.rs) 使用声明所属模块及上游的 Syntax IR。普通函数的 CTFE 合法性与 Pure 共用 ELIR 调用图，分别传播。泛型实例还需检查具体调用目标是否位于允许的依赖范围内。实现哈希包含编译器、宿主、模块语义及上游实现。

泛型实参的类型可见性由[符号解析器](../../crates/symbols/src/resolution.rs)在入口声明模块的作用域中判断。查找规范名称失败时，解析器从已有的 using 展开表中找出指向同一声明的可见别名，选取字典序最小的名称生成宿主实例签名。这样既能复用普通导入规则，也能保持实例缓存键稳定。跨目标构建保留模块编号，按宿主平台重新筛选源码声明，再展开 using 和宏。

前端为每个调用者保存它用过的 CTFE 文件集合。集合之外的文件修改不会使这条依赖失效。集合内保留文件级粒度，同一文件中未调用的函数体变化也可能触发重新求值。

### 内建模块

`std::builtin`、`std::bit`、`std::mem` 和 `std::atomic::intrinsics` 都可由构建计划提供虚拟模块。解析导入时先查找项目、目标 triplet 专用目录和通用目录，文件均未命中时才使用内置声明。虚拟模块不生成目标文件或 `.sym`，也可通过 `export import` 转导出。只有 `TargetInput::Builtin` 生成的声明会被标记为内建函数。项目同名模块按普通源码处理。`std::builtin` 的 `System` 枚举、函数声明和悬停文档均由编译器提供。

`std::atomic::intrinsics` 提供 `Order` 枚举和六个原子操作。标准库源码 `std/atomic.mml` 转导出这些符号，并用普通常量泛型方法实现 `AtomicNumeric<T>`。`#[atomic]#` 不限制成员声明或字段访问。只有在降低原子内建调用时才检查接收者的存储布局、整数位宽和内存序。指令从对象起始地址访问首字段，不把 union 的判别值当作成员存储。

### 声明与泛型缓存格式

`.sym` 和泛型 `.mg` 使用带格式版本头的 MessagePack，结构变更时必须更新格式版本。
现有旧 TOML 构建缓存需重新生成；Project.toml 和用户配置仍使用 TOML。

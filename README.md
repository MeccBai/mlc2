# MLC2

**中文** | [English](README.en.md)

**MLC 的目标是构筑一门没有明显短板的系统编程语言。**

写系统软件时，我们既要知道内存归谁、资源何时释放，也要关心程序跑得多快、改完一行代码要等多久。MLC 希望把这些问题一起解决，从桌面应用到没有操作系统的嵌入式固件，都能用同一套语言机制。

[从安装到 Hello World](docs/language/getting-started.md) · [语言指南](docs/language/README.md) · [嵌入式开发](docs/language/embedded.md) · [编译器实现](docs/compiler/README.md)

## 安全，有不止一种答案

MLC 采用与 Polonius 思路相近的[借用检查](docs/compiler/borrowing.md)。编译器沿控制流向前追踪引用可能来自哪里，再从使用点向后判断哪些借用仍然活跃。只要一个借用已经用完，就能在同一作用域内重新访问原来的值。

你无需为引用命名生命周期。函数有多个引用输入时，返回的引用默认可能来自其中任何一个。需要更精确地描述它来自哪个参数时，可以在签名中标明[来源关系](docs/language/language.md#返回引用的槽位契约)。

## 原生执行，快速构建

MLC 通过 LLVM 生成原生代码，无需虚拟机或垃圾回收器。资源随所有权转移，在作用域结束时自动清理。开发时，一个 `mlc` 命令就能完成项目创建、依赖管理、构建、运行和格式化。

在一组 **500 个模块、10 层依赖**的全量构建测试中，MLC 的两种构建模式都快于同组的 rustc 和 Clang + Ninja。

| 工具链 | 全量构建 | 仅更新时间戳 | 局部修改后构建 |
| --- | ---: | ---: | ---: |
| MLC instant | **658.6 ms** | — | — |
| MLC normal | **1,056.6 ms** | **332.4 ms** | **523.2 ms** |
| rustc Stable | 1,458.8 ms | — | — |
| rustc Nightly | 1,297.5 ms | — | — |
| Cargo + Stable | 2,338.1 ms | 1,722.0 ms | 1,463.9 ms |
| Cargo + Nightly | 2,191.4 ms | 1,529.1 ms | 1,558.8 ms |
| Clang + Ninja | 17,240.6 ms | 582.6 ms | 591.8 ms |

`instant` 跳过增量缓存，适合一次性构建。`normal` 保留缓存，按接口和泛型依赖决定重编范围。表中是该工作负载的构建耗时，横线表示未测。不同工具链承担的工作不同，结果不代表程序运行速度。

## 标准库也遵守同一套规则

MLC 的设计原则是，**标识符不因名字或所属模块获得编译器特权**。需要编译器提供的原语有明确的内建入口。标准库和你的代码都可以使用这些入口，组合出自己的抽象。

例如，编译器提供查询类型成员的能力。至于如何遍历字段、展示哪些内容、输出什么文本，由库代码决定。读到一个标准库调用，你可以一路跟进它的实现。

## 用通用的元编程和泛型机制写出高层功能

```mml
import std;

func main() -> i32 {
    val plus_two = std::lambda(
        (a: i32, b: i32) -> i32 { return a + b; },
        std::tuple!(2)
    );
    std::println!("2 + 40 = {}", plus_two(40));
    return 0;
}
```

这里有两个值得打开源码看看的例子。

- [`std::lambda`](packages/std/0.6.0/source/std/utils.mml) 用泛型和元组保存函数及绑定值。调用 `plus_two(40)` 时，绑定的 `2` 和传入的 `40` 一起交给原函数。
- [`std::format!`](packages/std/0.6.0/source/std/fmt.mml) 用宏遍历异构参数包，在编译期检查格式串和参数。你也能用[同一套工具](docs/language/macros.md)实现自己的格式协议和诊断。

[设计原则与取舍](docs/design.md) · [标准库指南](docs/language/stdlib.md) · [构建流程与缓存](docs/compiler/build_pipeline.md)

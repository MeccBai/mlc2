# MLC2

[中文](README.md) | **English**

**Our goal is to build a systems programming language with no obvious weak spots.**

When you write systems software, you care about who owns memory, when resources are released, how fast the program runs, and how long you wait after changing one line. MLC aims to address all four with the same language features, from desktop applications to bare-metal firmware.

[Getting started](docs/language/getting-started.md) · [Language guide](docs/language/README.md) · [Embedded development](docs/language/embedded.md) · [Compiler internals](docs/compiler/README.md) (guides in Chinese)

## Safety has more than one answer

MLC uses a [Polonius-like borrow checker](docs/compiler/borrowing.md). It tracks possible reference origins forward through control flow, then works backward from each use to determine which borrows are still live. Once a borrow is no longer needed, you can access the original value again in the same scope.

You don’t have to name lifetimes. When a function accepts several references, the compiler assumes a returned reference could come from any of them. You can specify a more precise [origin contract](docs/language/language.md#返回引用的槽位契约) in the signature.

## Native performance and fast builds

MLC compiles to native code through LLVM, with no VM or GC. Resources follow ownership and are released automatically at scope exit. One command, `mlc`, handles project creation, dependency management, building, running, and formatting.

In a full build of **500 modules across 10 dependency layers**, both MLC modes finished ahead of rustc and Clang + Ninja.

| Toolchain | Full build | Timestamp touch | Partial rebuild |
| --- | ---: | ---: | ---: |
| MLC instant | **658.6 ms** | — | — |
| MLC normal | **1,056.6 ms** | **332.4 ms** | **523.2 ms** |
| rustc Stable | 1,458.8 ms | — | — |
| rustc Nightly | 1,297.5 ms | — | — |
| Cargo + Stable | 2,338.1 ms | 1,722.0 ms | 1,463.9 ms |
| Cargo + Nightly | 2,191.4 ms | 1,529.1 ms | 1,558.8 ms |
| Clang + Ninja | 17,240.6 ms | 582.6 ms | 591.8 ms |

`instant` skips the incremental cache for one-off builds. `normal` keeps the cache and uses interface and generic dependencies to decide what to rebuild. These timings cover one build workload. The toolchains perform different amounts of work, and the table makes no claim about runtime performance. A dash indicates an unmeasured case.

## The standard library plays by the same rules

MLC follows a simple design principle. **No identifier gets compiler privileges because of its name or the module it belongs to.** Compiler primitives have explicit built-in entry points. Your code can use the same primitives as the standard library.

For example, the compiler can tell you which fields a type has. Library code decides how to traverse them, which ones to display, and what to print. You can follow a standard library call all the way to its implementation.

## Metaprogramming and generics powerful enough to build the library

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

Two examples are worth reading in the standard library source.

- [`std::lambda`](packages/std/0.6.0/source/std/utils.mml) uses generics and a tuple to store a function and its bound arguments. Calling `plus_two(40)` passes the stored `2` and the supplied `40` to the original function.
- [`std::format!`](packages/std/0.6.0/source/std/fmt.mml) uses macros to traverse a heterogeneous argument pack and check the format string against its arguments at compile time. The [same tools](docs/language/macros.md) let you build your own formatting protocols and diagnostics.

[Design decisions](docs/design.md) · [Standard library guide](docs/language/stdlib.md) · [Build pipeline and caching](docs/compiler/build_pipeline.md)

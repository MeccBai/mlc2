# MLC2

[中文](README.md) | **English**

[Embedded guide (Chinese)](docs/language/embedded.md) · [Minimal Cortex-M project](docs/language/embedded/)

MLC is a statically typed language for native and embedded development. The compiler emits LLVM IR and generates object files for the target platform. The project tool resolves dependencies, builds incrementally, and links the result.

## Design principles

1. **The standard library follows the same rules as user code.** A small set of compiler capabilities is exposed through explicit built-in symbols. The standard library implements formatting and reflection-based derivation with ordinary macros available to user code.
2. **Compose more behavior from a small set of orthogonal primitives.** Each mechanism has a distinct purpose. Pipelines lower to function calls, generic constraints compose, and type-bound macros use the shared macro system to generate interface implementations.
3. **Make semantics explicit and keep the mechanisms small.** Source code expresses visibility, mutable borrowing, and ownership transfer. The compiler handles type inference, generic instantiation, and automatic destruction.
4. **Check what is known at compile time.** Format macros validate the pattern and argument count at the call site.
5. **Keep runtime requirements explicit.** The language core supports targets without an operating system or a default heap. Libraries that allocate or use system services depend on the target providing those facilities.

A formatting macro inspects an argument pack, a stateful callback stores explicit captures in a tuple, and a lazy adapter implements `next()` over another source. Users can combine these same primitives in their own modules.

[Design decisions](docs/design.md) · [Standard library guide](docs/language/stdlib.md)

## How the design shapes the language

- **Types and resources** use postfix annotations and local inference. A `unit` is a named aggregate, and a `union` is a tagged choice among a finite set of types. A `res` owns its resource. Moves and scope exit determine when cleanup runs, so the source shows who owns a resource and when it is released.
- **Visibility and construction** have separate rules. `pub` controls access from outside a type, `export` controls access across modules, and `api` combines both. A Unit with private fields can only be constructed directly inside its own interfaces. Constructor methods can establish its invariants.
- **Compile-time mechanisms** use constraints, monomorphization, macro expansion, and constant evaluation to resolve work that can be determined statically. Explicit ABI declarations and `.sym` files define the boundary with C.
- **Compiler stages** keep semantic checks in the frontend. Typed ELIR records evaluation order, storage locations, and resource operations for LLVM IR generation. The build tool, formatter, and editor tooling consume the stages they need.

[Language and tooling](docs/language/README.md) · [Compiler implementation](docs/compiler/README.md)

# Built-in functions

See [explicit dynamic dispatch](virtual-dispatch.md) for `std::meta::VTable`, `ResVTable`, `VPtr`, `VMutPtr` and `ResVPtr`.

`cast`, `str::len`, `const_c_str`, `function_get` and `function_call` are compiler-owned names.
Import `std::mem` directly or through a re-export. Mark the enclosing function or method
with `#[unsafe]#`, or import `std::meta` and derive `std::meta::Unsafe` on the Unit.
The marker grants access only to methods defined in the Unit's own module.
Calling an authorized function does not grant its caller access to memory operations.

> **Safety:** All `std::mem` operations are low-level. They provide no direct memory
> safety checks. The caller is responsible for address validity, alignment, access
> bounds and lifetimes. Allocation failure checks alone cannot guarantee safe access.

```mml standalone
import std::mem;
#[unsafe]#
func main() -> i32 {
    val p:res = std::mem::alloc<i32>(10);
    p[0] = 42;
    // Consumes p. Do not use it after this call.
    std::mem::dealloc<i32>(p);
    return 0;
}
```

- `std::mem::address<T>(address)` creates a mutable reference at an integer address.
  Use `u32` on 32-bit targets and `u64` on 64-bit targets.
- `std::mem::alloc<T>(count)` allocates storage for `count` elements of `T`, returning
  an owning `res $mut T`. The allocated memory is uninitialized.
  Constant negative counts are errors. Runtime negative counts, size multiplication
  overflow, and null allocation results terminate the program through `abort`.
  A zero-size allocation still follows the allocator's result and the null check.
- `std::mem::null_alloc<T>(count)` initializes each resource to its declared null
  value, including owners nested in units and arrays. Ordinary fields are zeroed.
  Unions start with tag 0 and no active payload. This storage is safe to drop,
  but ordinary fields such as references may still need initialization before use.
- `std::mem::dealloc<T>(ptr)` consumes an owning resource whose base matches `T`,
  releases its allocation and invalidates the owner. Ordinary non-owning Ref values
  cannot be passed instead. Scope exit automatically cleans up resources not already
  moved or released. Units containing resources receive recursive cleanup.
- `std::mem::get_addr(value)` returns the address of a reference or function
  pointer as a target-width unsigned integer.
- `std::mem::unsafe_create(value)` moves one value into heap storage and returns
  a mutable reference. Call `std::mem::unsafe_delete(ptr)` exactly once through
  the original pointer to destroy the value and free the storage.
- `cast<T>(input)` converts numeric values. Reference casts are forbidden. Numeric conversions do not check value ranges. Integer narrowing keeps
  the low bits; widening respects source signedness. Float-to-integer conversion
  truncates toward zero; the truncated result must fit the destination type.
- `str::len(text)` accepts native `str` and returns its UTF-8 byte length as `u64`.
  Literal lengths are folded during compilation. Embedded NUL bytes count toward
  the length; the trailing C terminator does not.
- `text.first_byte()` returns the first raw UTF-8 byte as `u8`, or zero for an empty string.
- `str::as_ptr(text)` returns a read-only pointer to the UTF-8 bytes.
- `str::from_parts(ptr, len)` creates a view over an existing UTF-8 byte range.
- `const_c_str(text)` returns a read-only pointer for C APIs that expect
  NUL-terminated input. String literals already include a trailing NUL.
  See [Native str](str.md) for pointer lifetime and raw view requirements.

Ordinary initialization, assignment, and return conversions continue to reject
out-of-range integer constants. A later implicit narrowing remains checked:
`var x:i8 = cast<i32>(300);` is still invalid.

Type names are not conversion functions: `i8(300)` is unsupported. The only
builtin conversion interface is `cast<i8>(300)`.

`function_get(name)` obtains a function pointer; `function_get<T,...>(name)`
explicitly instantiates its generic target. The pointer type is `func(args) -> T`;
invoke it with `pointer(args...)` or `function_call(pointer, args...)`. An indirect call supplies every
parameter explicitly, including ENV parameters. Interface method addresses
and capturing lambdas are not supported.

Resource ownership does not provide a complete borrow checker. Ordinary references
can be indexed, and callers remain responsible for bounds and alias lifetime safety.
Allocation failure is not a recoverable null result and does not unwind or run cleanup.

## Numeric constant intrinsics

Integer types expose `min()` and `max()` for their exact limits. `f32` and `f64` expose `min()` and `max()` for their most negative and largest finite values, `min_positive()` for the smallest positive normal value, and `epsilon()` for the spacing above 1. The same intrinsics are also available with the `std::` prefix.

```text
const upper:u32 = u32::max();
const lower:i32 = i32::min();
const tolerance:f64 = f64::epsilon();
```

These compiler-owned, zero-argument functions return typed compile-time constants, including in default/debug builds. They do not require importing a library module, accept no generic arguments and do not enable implicit narrowing or signedness conversion. Call them directly; they are not runtime function-pointer targets.

## todo()

内建 todo() 接受零个参数，可填入有预期类型的表达式位置：

~~~m2
unit Item { pub value: i32; };

func load() -> Item {
    return todo();
}

func main() -> i32 {
    var result: f64 = todo();
    return 0;
}
~~~

它不产生真实的替代值。正常编译后，一旦执行到该位置，就打印当前源文件、行、列
和 not implemented (todo)，然后调用退出接口以 -1 结束进程。无需 import std。
退出码在不同操作系统上可能表现为不同的非零整数。编辑器分析只检查它，不执行它。

## Builtin configuration queries

Import `std::builtin` directly or through `std` before calling its functions, including `abort()`. A project module at `std/builtin.mml` overrides the built-in module and uses ordinary function semantics.

`import std::builtin;` exposes `std::builtin::System` with the variants `Windows`,
`Linux`, and `Macos`. The constant function `std::builtin::host_os()` returns the
system running the compiler. During cross-compilation it still returns the host
system. Release builds can eliminate branches based on this constant.

`std::builtin::is_debug()` returns a compile-time `bool`.
The default and Debug profiles return `true`. Release and RelWithInfo
return `false`. Inside a compile-time entry and the helpers it executes,
`is_debug()` always returns `false`, and `size<T>()` uses the host layout.

`std::builtin::source_location()` yields the call site as a compile-time `str` in `file:line:column` format. These queries share `std::builtin` with `abort()`. Importing `std` also exposes the module. The former `std::host` module is no longer provided.

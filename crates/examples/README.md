# MLC examples

The files in `sources/` are independent programs embedded in the compiler.
Each source explains its topic, run command, and expected output in English.

```powershell
mlc example list
mlc example hello-world > hello.mml
mlc run hello.mml
mlc example index-operators > index_operators.mml
mlc run index_operators.mml
mlc example vectors > vectors.mml
mlc run vectors.mml
mlc example strings > strings.mml
mlc run strings.mml
mlc example formatting > formatting.mml
mlc run formatting.mml
mlc example const-functions > const_functions.mml
mlc run const_functions.mml
mlc example pipelines > pipelines.mml
mlc run pipelines.mml
mlc example macros > macros.mml
mlc run macros.mml
mlc example type-bound-macros > type_bound_macros.mml
mlc run type_bound_macros.mml
```

Listing and printing source need no project, configuration, or LLVM initialization.

`index-operators` defines `Index` and `IndexMut` on a pair. Writable receivers
prefer `IndexMut`. Use `pair.at(i)` to select the read-only method explicitly.
`vectors` and `strings` show how to concatenate with `+`, compare with `==`,
and write through a returned reference with `$value[i] = replacement;`.
String indices count bytes.

Ordinary examples use `std::println!` and `std::print!`. The standard-library
examples cover owned String storage, non-owning byte-length views, `format!`,
and custom Display implementations. The dedicated `c-interop` example covers
C ABI declarations, `printf`, and NUL-terminated strings.

`macros` defines a directly callable `macro func` with a fixed argument and a
heterogeneous pack. `type-bound-macros` uses `macro<T>` and field reflection to
generate methods with a standalone binding and a `macro unit` group.

Resource examples distinguish explicit deallocation from automatic cleanup after
ownership transfer. Floating-point narrowing uses an explicit `cast<f32>`.

Tests parse every source, verify CLI source output, and build and run every
example with exact expected stdout comparisons.

The `const-functions` example evaluates loops, recursion and nested calls in
`const` initializers. It also shows an immutable `val` binding initialized by a
runtime function call. Const functions can call const functions and compiler
intrinsics. Const functions can pass references to other const functions. Calls
from ordinary functions or global initializers cannot pass pointer parameters,
including pointers nested in arrays, units or unions. Non-const calls, C function calls and access to global
var or val bindings are errors. Global const bindings and local pointer operations
are allowed.

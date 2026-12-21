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

## Examples to try next

| Topic | Example | What to observe |
| --- | --- | --- |
| Single-object allocation | [unsafe-object](sources/unsafe_object.mml) | Update a field through its address, then delete the object and watch its ticket release. |
| Foreign handles | [ffi-resource](sources/ffi_resource.mml) | Bind a C allocation directly to a resource and move the owner before cleanup. |
| Shared ownership | [shared-owners](sources/shared_owners.mml) | Clone an Rc locally and send an Arc clone to a worker. |
| Scoped locking | [mutex](sources/mutex.mml) | Keep two totals consistent and release the guard on each loop iteration. |
| Resource handles | `resource` | Moving handle 0 closes it exactly once. The -1 sentinel is skipped. |
| Typed registration | `generic-resource` | A generic cleanup callback runs when the owner leaves the block. |
| Nested cleanup | `nested-resources` | A replacement and scope exit each release one occupied slot. |
| Borrow lifetime | `iterator-lifetime` | Move the push before the final iterator read to see a borrow conflict. |
| Two-phase borrow | `two-phase-borrow` | Read a vector while preparing arguments to its own push method. |
| Checked lookup | `option`, `option-mut` | Match a missing value and update a present one through a mutable reference. |
| Errors | `result` | Handle a typed failure and unwrap a known success. |
| Operators | `compound-assignment`, `operator-env` | Evaluate a target once and supply an operator with a scoped fee. |
| Function signatures | `environment`, `documented-api` | Override environment parameters and document a generic signature. |
| Homogeneous packs | `standard-packs`, `operator-pack` | Infer vector elements, create an empty vector and sum custom values. |
| Reflection | `meta-options`, `meta-auto-call` | Inspect union alternatives, expand enum literals and format a referenced field. |

For example, save and run the handle policy with:

```powershell
mlc example resource > resource.mml
mlc run resource.mml
```

The `const-functions` example combines loops, recursion, local references and
a call to an ordinary helper during constant evaluation. The compiler checks
the reachable call chain for forbidden operations such as C FFI or access to
runtime globals.

## Enum specialization

```powershell
mlc example specialization -o offers
cd offers
mlc run
```

The two implementations of `Offer` use different fields and methods. The entry
point binds the original price with `std::lambda` and prints
`Fixed: 175, Percent: 170`. Remove `import percent;` to see how a missing
specialization is diagnosed.

## Verification

`cargo test -p mlc_examples` checks parsing and the catalogue.
`cargo test --test examples_cli` compares the printed source with every bundled file.
On Windows with the bundled linker and UCRT, run the end-to-end check with
`cargo test --test msvc_cli all_examples_link_and_run_with_msvc_ucrt -- --ignored`.
It builds each example, runs the executable and compares its standard output.

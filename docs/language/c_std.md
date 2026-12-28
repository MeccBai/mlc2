# C standard library declarations

These modules provide raw C ABI declarations. Header inputs are converted to declaration-only .sym files during installation; import does not parse C headers.

| Module | Functions | Location |
| --- | --- | --- |
| c_std::lib | Numeric parsing, allocation, abs, abort/exit, random numbers and environment operations | universal/lib.h |
| c_std::string | Memory copying/comparison, string length, copying, search, tokenization and error messages | universal/string.h |
| c_std::io | Console and file I/O, buffering, formatted input/output, temporary files and filesystem names | universal/io.h |
| c_std::math | Double and float trigonometry, powers, logarithms, rounding and related operations | universal/math.h |
| c_std::ctype | Character classification and case conversion | universal/ctype.h |
| c_std::locale | setlocale | universal/locale.h |
| c_std::lib_platform | Windows long-width atol/labs/strtol/strtoul | each Windows triplet |
| c_std::io_platform | Windows long/fpos_t offsets and explicit 64-bit seeking | each Windows triplet |
| c_std::time | Windows tm, clock and explicit UCRT 64-bit time APIs | each Windows triplet |
| c_std::runtime | Existing abort, abs, fwrite, snprintf, strcmp and UCRT helpers | each Windows triplet (unchanged) |

Modules follow their role in c_std rather than C header filenames: use c_std::io (not stdio), c_std::lib (not stdlib), c_std::string::strcmp and c_std::io::fwrite. The old io.toml has been replaced by io.h. runtime retains the existing declarations for compatibility with standard-library internals.

## Example

```mml standalone
import c_std::lib;
import c_std::string;
import c_std::math;
import std;

#[unsafe]# func main()->i32 {
    val n=c_std::lib::atoi(const_c_str("42"));
    val length=c_std::string::strlen(const_c_str("hello"));
    std::println!("n={} length={} sqrt={}", n, length, c_std::math::sqrt(81.0));
    return 0;
}
```

## ABI and ownership

These headers describe the compiler's currently supported 64-bit ABIs: C int is i32, size_t is u64, and long long is i64. Size arguments generally need explicit cast<u64>(...) in MLC. Character buffers use i8 pointers; const_c_str supplies NUL-terminated input. Returned pointers are raw C pointers, without automatic ownership or lifetime tracking. Only free memory allocated by the matching C allocator; do not free strings returned by getenv, strerror or setlocale.

FILE is an opaque void pointer. Open it with fopen/tmpfile and close it with fclose. C stdout/stderr globals and FILE internals are not exposed. Windows tm is a complete nine-i32 struct. Its tm_year counts years since 1900 and tm_mon starts at zero.

Functions involving C long, fpos_t, time_t or tm layout are kept out of universal even when the function name is standardized. Windows time uses explicit _time64/_gmtime64_s-style exported names, avoiding header-only aliases. Linux/macOS target-specific versions are not supplied by this Windows bundle.

Function-pointer APIs (qsort/bsearch/atexit/signal), va_list APIs, long double, wide-character and macro-only interfaces are omitted because the restricted parser cannot faithfully describe them. UCRT does not export callable fabsf/frexpf/hypotf/ldexpf symbols, so those four names are omitted; the corresponding double APIs are available. C macro constants and globals are not synthesized.

## Owning a C pointer

Calls to imported C functions require an unsafe context, including calls through function pointers. Mark the calling function with `#[unsafe]#`.

Use `ffi = only;` on a pointer resource when the owning handle must come directly from an imported C function. Bind the return value in the resource declaration. Saving the pointer in an ordinary variable first prevents promotion. You can then move the resource to another owner.

The [ffi-resource example](../../crates/examples/sources/ffi_resource.mml) pairs `malloc` with `free`. For an open file, pair `fopen` with `fclose`. Borrowed pointers such as the result of `getenv` must stay borrowed. The resource policy cannot determine whether a C function transfers ownership.

## Preparing declarations

```powershell
mlc setup --triplet x86_64-pc-windows-msvc
```

The platform C library must provide the functions you call. Some targets require additional linker options for math functions.

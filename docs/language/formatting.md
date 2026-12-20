# Formatting and console output

Import the standard library and optionally introduce local macro aliases:

```mml
import std;
using _ = {std::format, std::print, std::println};

func main() {
    val message = format!("value = {}", 42);
    print!("{}", message.view());
    println!("; ready = {}", true);
    println!("");
}
```

All five macros accept a native `str` pattern followed by values satisfying
`std::fmt::Display`. Patterns support `{}` placeholders and `{{` / `}}` literal
braces. Placeholder counts are checked during compilation. The pattern must
resolve to a string literal during macro expansion. `str` is native and requires no
standard-library import; see [Native str](str.md). Width, precision, and named
placeholders are not implemented. See [macro functions](macros.md) for custom
macros and argument packs.

`format!` returns `std::String`. `print!` and `println!` write to standard output.
`eprint!` and `eprintln!` write to standard error. The `ln` variants append a
newline, so `println!("")` writes an empty line. The output macros return no value.
Each argument is evaluated once and follows ordinary parameter ownership rules.

The compiler checks brace syntax before counting arguments. For example,
`println!("{value}", 42)` reports an invalid format string. Use `println!("{}", 42)`
to print the value or `println!("{{value}}")` to print the literal text `{value}`.
For a valid pattern with the wrong number of arguments, the diagnostic includes
both counts. For example, `format!("{} {}", 42)` expects two values and receives one.

Floating-point output uses general formatting with up to 17 significant digits. Negative zero is displayed as -0. Infinities and NaNs are displayed as inf, -inf, nan, or -nan.

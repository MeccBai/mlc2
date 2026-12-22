# Formatting implementation

The private `std::fmt::FormatWriter` borrows the result buffer and appends literal
segments in batches. Finalization fills the existing buffer; it does not clone
an owned String. Each primitive conversion uses stack scratch space and creates
its returned String with a single allocation. Custom Display implementations
continue to use the same `format($self)->String` contract.

The compile-time format plan records the byte offsets and kinds of placeholders
and the byte offsets of escaped braces. At expansion each pack element gets an
integer-capable or Display-only formatting path. The writer reads that element's
placeholder kind at runtime, and a radix request for a noninteger Display value
reports an error and aborts. Argument count and pattern syntax are checked at
compile time.

Integer conversion in `std::fmt::radix` handles decimal, binary, octal and both
hexadecimal alphabets with a shared stack buffer. Signed conversion stores an
unsigned magnitude, which covers the minimum signed 64-bit value.

Floating-point conversion in `std::fmt::float` uses the Windows CRT `_ecvt_s` only for rounded significant digits; punctuation, trailing
zero removal, sign and scientific notation are handled by the standard library.
It preserves the previous 17-significant-digit general format, including f32
promotion to f64. Negative zero is `-0`; infinities and NaNs use `inf`, `-inf`,
`nan`, and `-nan`. There are no `snprintf` calls in the formatting library.

`print!` and `println!` assemble one result and write it through buffered CRT
`fwrite`, sharing stdout with C stdio. The newline variants append a newline before the write.
Partial writes are retried until completion or until the stream makes no progress.
Explicit byte counts preserve embedded NUL bytes and percent signs. No per-byte
`putchar` calls or variadic format-string dispatch are used for these macros.

# 内建字符串 str

`str` 是内建的 UTF-8 字符串类型，字符串字面量会推断成 `str`，可以直接作为参数和返回值使用。

~~~text
func greeting() -> str { return "hello"; }

func main() {
    val label: str = greeting();
    var buffer: [i8: 4] = "a中";
    val writable = str::mut_from_parts(@mut buffer[0], 4);
    val tail: mut str = str::mut_view(writable, 1, 3);
    val readonly: str = str::view(tail, 0, 3);
    const bytes: u64 = str::len("中\0文");
    const status: str = "ready";
}
~~~

普通 `str` 只提供只读字节访问，也允许用运行时值初始化。`mut str` 表示可写缓冲区上的视图，由 `str::mut_from_parts(ptr, len)` 从可写的 `$mut i8` 指针构造。字面量和只读 `str` 不能转换为 `mut str`。

`str::eq(a, b)` 按字节比较。`str::at(text, index)` 按零基字节索引返回 `u8`。`str::view(text, start, length)` 返回只读视图。`str::mut_view(text, start, length)` 只接受 `mut str`，返回 `mut str`。两种切片都使用字节偏移和长度，并检查 UTF-8 边界。

需要编译期值时，使用 `const name: str`，也可以写 `var name: const str`。

`text.first_byte()` 返回首个 UTF-8 字节，类型为 `u8`。例如 `"+".first_byte()` 为 `43`，`"中".first_byte()` 为 `228`。空字符串返回 `0`。

`str::len(text)` 返回 UTF-8 字节数，嵌入的 NUL 也计入长度。`str::as_ptr(text)` 返回只读字节指针。`str::from_parts(ptr, len)` 从只读字节指针和长度创建视图，调用者须保证该范围是有效的 UTF-8，且在视图使用期间持续有效。

`const_c_str(text)` 用于把以 NUL 结尾的字符串传给 C。字面量和 `String.view()` 提供结尾 NUL。从原始字节创建视图时，需要由调用者保证结尾 NUL 存在，或者向 C API 显式传入长度。

导入 `std` 后，`text.to_string()` 与 `std::String::from(text)` 等价。两者都会将 `str` 的全部字节复制到独立的 `String`，保留内嵌的零字节。反向转换使用 `String.view()`，它返回借用原缓冲区的 `str`。`String.append(text)` 接收 `str`。格式化宏的参数声明为 `pattern: str`，格式模板应在编译期确定。

显式声明的字节数组，例如 `var bytes: [i8: 5] = "hello";`，仍然按数组复制和修改。

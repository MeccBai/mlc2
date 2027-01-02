# MLC 语言语法与示例

本文描述当前编译器已经支持的源码语法，不把设计草案当作已实现功能。
源码文件使用 `.mml` 后缀。
标为 `mml standalone` 的代码块可以单独保存为 `.mml` 文件，用 `mlc ll 文件名.mml` 检查。其余示例可能省略上下文、依赖其他模块或演示错误。
构建与 CLI 参数见 [CLI 文档](cli.md)。

## 1. 最小程序

入口通常为无参数、返回 i32 的 main，由构建端生成入口适配。
普通 main 不需要为了成为入口而加 C ABI attribute。

```mml standalone
import std;

func main() -> i32 {
    std::println!("Hello World!");
    return 0;
}
```

普通输出使用 std::println!，不需要构造 C 字符串。常用 C API 声明模块见 [c_std](c_std.md)。
可以用 `mlc build main.mml` 构建、`mlc run main.mml` 构建并运行，或 `mlc ll main.mml` 只生成 LLVM IR。

四种构建模式见 [CLI 文档](cli.md)。

### 进程参数与环境

`mlc run main.mml -- "hello world" --verbose` 将分隔符后的两个实参传给程序。入口签名仍为 `func main() -> i32`。

```mml standalone
import std;
import std::env;

func main() -> i32 {
    var i: u64 = 0;
    while i < std::env::argc() {
        std::println!("{}", std::env::arg(i));
        i += 1;
    }
    return 0;
}
```

- `argc() -> u64` 包含程序自身，`arg(0)` 为启动时的程序名。
- `arg(index: u64) -> str` 借用进程参数，越界终止程序。Windows 启动时将宽字符参数转为 UTF-8。
- `args() -> Vec<String>` 按顺序复制全部参数。
- `get(name: str) -> Option<String>` 返回环境变量的副本，缺失时返回 `None`，空值仍为字符串。
- `current_dir()` 和 `current_exe()` 分别返回当前工作目录和可执行文件路径，类型均为 `String`，系统查询失败时终止程序。

## 2. 词法与标点

标识符匹配 `[a-zA-Z_][a-zA-Z0-9_]*`，区分大小写。
空格、Tab、LF、CRLF 均可分隔 token。实现注释使用独占一行的 `//`，放在声明、语句或列表元素的边界。
全局定义块的右花括号后禁止加分号。分组 `using` 和以接口块结束的 `generic` 也遵循这条规则。
全局变量声明始终以分号结尾，即使初始化表达式以右花括号结束，例如 `global val p = Point{1};`。import、普通 using 和 union 仍需要分号。块内的方法宏绑定、字段和局部变量声明仍需要分号。

```mml standalone
// 注释必须独占一行。
func main() -> i32 {
    // 默认 i32
    val number = 123;
    // 默认 f64
    val fraction = 1.5;
    val scientific = 1.0e3;
    val enabled = true;
    if enabled && fraction < scientific { return number; }
    return 0;
}
```

整数支持十进制、十六进制（`0x`、`0X`）、二进制（`0b`、`0B`）和八进制（`0o`、`0O`）。没有进制前缀时按十进制读取，`012` 等于 12。负数由一元 `-` 构成。

```mml
val mask = 0xFF_00;
val flags = 0b1010_0011;
val mode = 0o755;
val count = 1_000;
val offset = -0X2A;
```

整数的两个相邻数字之间可以写一个 `_`。不能紧跟前缀、连续使用或放在末尾，例如 `0x_FF`、`1__000`、`0b10_` 都不合法。进制和分隔符不改变整数类型推断规则。

浮点支持小数和指数形式，例如 `1.5`、`.5`、`1.`、`1e3`，不支持下划线。
不提供字符字面量或字面量类型后缀。
字符串为双引号 UTF-8 文本，支持 `\n`、`\r`、`\t`、`\0`、`\\`、`\"`；
未知转义报错。字节容量按解码后的 UTF-8 长度计算，而不是字符数。

以下单词是保留关键字，不能用作标识符。

doc、macro、static、interface、pre、check、override、union、impl、func、var、val、
const、mut、res、resource、unit、using、generic、enum、
import、export、pub、global、api、in、true、false、if、else、while、for、break、
continue、match、return、null、anonymous、env。

`_` 表示 match 默认分支或 using 省略的别名。
`null` 可以声明引用句柄资源的空值，也可以初始化对应的 `res` 绑定。普通引用禁止在声明、赋值、传参、返回或聚合初始化时直接使用 `null`，即使在 `unsafe` 中也一样。

调用 MLC 函数时，调用方必须保证普通引用参数（包括 `$self` 和 `$mut self`）非空。来自 FFI、裸地址或可空资源的指针必须先确认有效，再作为普通引用传入。共享引用允许指向同一份只读数据，可变引用要求独占访问。`unsafe` 代码也必须遵守这些约定，编译器不会自动插入判空。

嵌套泛型允许连续 `>>`、`>>>` 闭合，`<<`、`>>` 不再是移位运算符；
泛型类型紧接 `=>` 时写 `Type<T> =>`，避免 `>=` 合并。

## 3. 类型

类型后置：变量、字段及参数写成 `name:Type`，函数返回类型写成 `-> Type`。

| 类型形式            | 含义               | 示例           |
|---------------------|--------------------|----------------|
| i8、i16、i32、i64   | 有符号整数         | i32            |
| u8、u16、u32、u64   | 无符号整数         | u32            |
| f32、f64            | 浮点数             | f64            |
| bool                | 布尔值             | bool           |
| Name / module::Name | 命名类型           | Point          |
| Name<T,...>         | 泛型类型的具体应用 | Box<i32>       |
| [T:N]               | 固定长度数组       | [i32:10]       |
| $T                  | 普通只读引用       | $i32           |
| $mut T              | 普通可变引用       | $mut i32       |
| res $T / res $mut T | 拥有内存资源的引用 | res $mut i32   |
| func(T1,T2)->R      | 函数指针           | func(i32)->i32 |
| func(T1,T2)         | 无返回值函数指针   | func(i32)      |

类型形式可以递归组合，如 `[func(i32)->i32:2]`、`$[i32:10]`。
数组长度必须是可解析为 usize 的整数字面量，不是任意常量表达式。
省略函数返回类型表示不返回值，不需要写 void。
函数返回值的顶层可变性为可变；引用所指对象的可变性仍由 $ / $mut 决定。

## 4. 变量、常量与赋值

函数的具名参数默认和 `val` 绑定一样不可重新赋值。需要修改参数本身时写 `var`，不允许显式写 `val`。方法的普通参数、泛型函数、`const func`、Driver 和环境参数遵循同一规则。环境参数写成 `env var n:i32`。接收者和宏参数沿用各自的规则。

```mml
func bump(var n:i32, out:$mut i32) {
    n += 1;
    $out = n;
}
```

这里修改的是 `n` 的局部副本。`out` 本身不能重新绑定，但 `$mut` 允许写入它指向的对象。要修改引用绑定，写 `var out:$mut i32`。参数上的 `var` 不影响调用方式、函数类型或 ABI。多余的 `var` 会产生警告。

| 声明                         | 语义                   |
|------------------------------|------------------------|
| var name[:Type] = value;     | 可修改的变量           |
| val name[:Type] = value;     | 初始化后不可重新赋值   |
| const name[:Type] = value;   | 必须由编译期常量初始化 |
| global val / const ... | 当前模块的全局变量     |

全部变量必须初始化。省略类型时由右侧推断。
如果局部 `var` 只用于读取，`mlc build` 和 LSP 会提示改用 `val`。写入字段或数组元素、取得可变借用、调用需要可变接收者的方法都需要可变性。未使用的变量只报告未使用警告。

如果局部的 `@mut` 引用只用于读取，编译器会建议改用 `@`，显式标注的 `$mut T` 也应改为 `$T`。修改后，如果原变量不再需要可变性，才会提示把它改为 `val`。
函数参数和方法的 `$mut self` 仅按当前函数体判断。把引用传给要求可变引用的参数会保留可变性。修改签名前请核对 generic 和虚表的契约。通过宏的 `Args` 传入引用时，检查会考虑展开后的实际用法。例如 `std::println!("{}", s)` 仅读取整数引用 `s`。

将有返回值的调用单独写成语句（例如 `read();`）会触发忽略返回值警告。嵌套调用只检查最外层被丢弃的结果。`void` 调用不触发这条警告。

如果函数必须保留固定签名，可以在函数、方法、`const func` 或宏函数上使用 `#[no_warning]#`。它会在 `Strict` 生效前关闭该定义内的全部警告。调用方和被调用的其他函数仍独立检查，错误始终报告。

```mml
#[os(windows)]#
#[no_warning]#
func destroy(lock: $mut u64) {}
```
全局声明仅允许 `global val` 和 `global const`，只有 `global const` 可以导出。全局 `val` 的类型不能直接是普通借用引用，包括 `$T`、`$mut T` 和多级引用，显式声明和自动推断遵循同一规则。可以在函数中用 `@` 借用全局 `val`。
全局初值能在编译期求出时，在所有动态初始化开始前就已可用，包括可求值的 `const func` 调用。同一文件内可以前向引用 `global const`，禁止循环依赖。初始化表达式及其调用的函数和方法均不得访问 `global val`，即使该值已经静态初始化。初始化期间不能通过函数指针调用函数。初始化函数中的局部资源可能触发的释放函数也遵循这些限制。其余声明按定义顺序执行一次。数组或结构体中只要有一项需要运行期求值，整个值就按动态方式初始化。
局部 val 引用自身不可重绑，但若其 pointee 为可变，仍可通过引用修改 pointee。
const 不是任意函数的编译期执行；普通用户函数调用不能作为 const 初始化器。

```mml standalone
global val start:i32 = 1;
global const limit:i32 = 10;

func main() -> i32 {
    var value = start;
    val fixed:i32 = 2;
    const folded = (2 + 3) * 4;
    value = fixed + folded;
    value += limit;
    return value;
}
```

赋值左侧可以是可变变量、字段、索引或解引用，不限于变量名称。
支持数值复合赋值 `+=`、`-=`、`*=`、`/=`、`%=`，只能作为语句使用。
左侧地址只求值一次，随后读取旧值、计算右侧并写回；例如 `array[next()] += 2`
只调用一次 `next()`。右侧按整体参与运算，`x *= a + b` 等价于将 x 乘以 `(a + b)`。
沿用可变性、访问权限和数值范围检查；不允许修改 val/const 或只读引用的内容。
右侧数值常量按左侧类型规范化，运行期操作数需保持相同的数值类型，跨类型请显式 cast。
不支持变量遮蔽：局部变量不得覆盖当前可见的变量、参数、泛型参数或 self。
同一模块的命名符号不允许重名，因此也不提供同名函数重载。
`export global const` 可通过 `module::variable` 访问。未导出的名称只在定义模块内可见。全局声明不支持 `api`。
初始化可以分配内存、构造资源，也可以通过 `#[unsafe]#` 函数调用 C FFI。普通运行期可以调用读取全局 `val` 的导出函数。

### 数值赋值与显式转换

初始化允许无损数值转换；可求值常量根据目标范围和精度检查。
运行期转换只有在源类型全部取值均可无损表示时才隐式允许。
整数赋值同样遵循这条规则。例如 `i32` 可以直接赋给 `i64`，反向赋值需要显式写 `cast<i32>(value)`。
普通函数实参仍遵循参数类型检查，不能假设初始化宽容适用于所有调用。

```mml standalone
func main() -> i32 {
    val positive:u32 = 10;
    val exact:f32 = cast<f32>(1.5);
    val small:i8 = 12;
    val wider:i32 = small;
    val deliberate:i8 = cast<i8>(300);
    if positive == 10 && exact == 1.5 && deliberate == 44 { return wider; }
    return 0;
}
```

`var x:i8 = 300;`、`var x:u32 = -1;`、`var x:f32 = 0.1;` 会报范围或精度错误。
浮点窄化必须显式使用 cast：即使 10.0 可精确表示，`var a:f32 = 10.0;` 仍报错，应写 `var a:f32 = cast<f32>(10.0);`。
cast<T>(value) 表示主动转换，不按目标数值范围拒绝输入；它不是饱和转换。
`cast` 只支持基本类型之间的转换。即使在 `#[unsafe]#` 函数里，也不能用它转换引用或函数指针。需要读取地址时使用 `std::mem::get_addr`，从有效地址构造引用时使用 `std::mem::address<T>`。
数值转换写作 `cast<i8>(300)`，不支持 `i8(300)` 这样的类型名调用。

## 5. 表达式与运算符

| 优先级：高 → 低 | 语法                                                      |
|-----------------|-----------------------------------------------------------|
| 分组、后缀访问  | (expr)、call(...)、expr.member、expr->member、expr[index] |
| 前缀            | -expr、!expr、@expr、@mut expr、$expr              |
| 乘除余          | *、/、%                                                   |
| 加减            | +、-                                                      |
| 大小比较        | <、<=、>、>=                                              |
| 相等比较        | ==、!=                                                    |
| 短路与          | &&                                                        |
| 短路或          | \|\|                                                      |
| 管道            | \|                                                       |

同级二元运算左结合，括号改变结合次序。比较返回 bool，&& / || 保持短路求值。

数值比较先将左右操作数提升到公共类型。整数比较保留双方的取值范围，例如 `-1 < cast<u64>(1)` 为真。`f32` 与 `f64` 混合比较时提升到 `f64`。整数与浮点数混合比较也使用 `f64`，超过 53 位有效二进制位的整数可能发生舍入。提升仅作用于当前比较，不改变变量类型。
位运算使用 `std::bit`，不支持 `&`、`|`、`^`、`~` 运算符。取引用用 `@`，解引用用 `$`。

禁止链式比较。区间判断写成 `a < b && b < c`。
不同运算符仍要求合法操作数类型，不因共享表格就允许任意类型运算。
赋值是语句，不是可嵌入其他表达式的赋值表达式；不提供 ++、--、+= 或三元 ?:。

```mml standalone
import std::bit;

func main() -> i32 {
    val a = 5;
    val b = 3;
    val arithmetic = a + b * 2;
    val grouped = (a + b) * 2;
    val remainder = arithmetic % 4;
    val bits = std::bit::xor(std::bit::or(std::bit::shl(a, 1), b), 1);
    val condition = a > b && b != 0;
    if (condition) { return grouped + remainder; }
    return cast<i32>(bits);
}
```

### 按位内建函数

先用 `import std::bit;` 导入位运算模块，也可以从转导出它的模块取得这些函数。

`std::bit::and(a,b)`、`xor(a,b)`、`or(a,b)`、`shl(a,b)`、`shr(a,b)` 接收两个参数；
`std::bit::not(a)` 接收一个参数。所有参数必须为 BaseType，二元操作的位宽必须一致，
不会为整数字面量自动调整位宽。整数、bool 和浮点数均可使用；浮点数按原始二进制位解释，
不进行数值转换。结果是同位宽的无符号整数右值，bool 结果仍为 bool，不转换回浮点类型。
右移补零。常量参数可直接折叠，运行时参数直接生成对应位运算，不产生函数调用。

## 6. 数组与字符串

数组初始化固定使用 []，不使用 {}。
显式容量的数组允许少填元素：给出 warning，未填部分清零；多填报错。
这是初始化规则，不代表不同长度数组可以任意互相赋值。

```mml standalone
func main() -> i32 {
    var inferred = [1,2,3];
    // warning，后面三个元素补 0
    val padded:[i32:5] = [1,2];
    // warning，全部补 0
    val empty:[i32:4] = [];
    val nested:[[i32:2]:2] = [[1,2],[3,4]];
    var text:[i8:20] = "hello world";
    text[19] = 0;
    inferred[1] = nested[0][1];
    return inferred[1] + padded[4] + empty[0];
}
```

字符串可以初始化容量足够的 i8 字节数组；多余空间清零。
未指定数组类型的字符串字面量推断为原生 `str`，其绑定保存编译期内容且不可重新赋值。
`str::len(text)` 返回 UTF-8 字节长度；`str` 不隐式转换为指针，调用 C 时显式使用
`const_c_str(text)`，其静态只读存储附带终止零。显式初始化 i8 数组时仍按数组容量复制、补零，
不会额外扩展数组。标准库格式化宏的格式串参数使用 `str`，详见 [str 类型](str.md)。

## 7. Ref、取引用、解引用与索引

```mml standalone
func main() -> i32 {
    var value = 10;
    val readonly:$i32 = @value;
    val original = $readonly;
    val writable:$mut i32 = @mut value;
    $writable = 20;

    var array = [1,2,3];
    val array_ref:$mut [i32:3] = @mut array;
    ($array_ref)[1] = 9;
    return original;
}
```

@ 默认创建只读 Ref，@mut 显式创建可变 Ref；val / const 值不能获得可变借用。
通过可变引用向调用方写入借用时，必须在签名上声明[参数写回关系](#参数写回)。这一规则也适用于含借用的聚合类型和 `str`。普通数值字段和 `res` 的所有权转移不需要写回标注。

普通 Ref 不拥有内存，也不会析构其指向内容。
引用可以继续取引用，$$T 表示更深层级。
索引接受数组与整型索引；Ref 的索引访问已开放，可用于指针指向的动态存储。
普通 Ref 的索引不携带容量，不提供自动长度或完整边界安全保证。
取引用和解引用的组合注意优先级，复杂表达式可以明确加括号。

### 运算符重载与 ENV

`#[operator(Add)]#` 将普通 interface 绑定到运算符。重载须和 Unit 位于同一模块，使用 `pub`，导出随 Unit。除 `Call`、`IndexMut` 和 `DerefMut` 外均要求只读 `$self`。每种算术或比较运算符只允许一个重载。算术和比较重载的左右操作数必须是同一个具体 Unit 类型。右参可以按值或以只读引用接收。算术重载返回该 Unit，比较重载返回 `bool`。

支持 `Add`、`Sub`、`Mul`、`Div`、`Mod`、`Eq`、`NotEq`、`Great`、`Less`、`GreatEq`、`LessEq`、`Index`、`IndexMut`、`Deref`、`DerefMut` 和 `Call`。各运算独立绑定。复合赋值通过对应的算术运算求值再写回，左侧位置只求值一次。如果运算符通过 `$self` 共享借用左侧对象，右侧不能同时通过 `@mut` 修改它。

### 括号重载

Unit 可以像函数一样调用。每个 Unit 只能从下表中选择一种运算符，绑定一个公开方法。

| 运算符 | 接收者 | 满足的标准库约束 |
|---|---|---|
| `Call` | `$self` | `Callable`、`CallableMut`、`CallableOnce` |
| `CallMut` | `$mut self` | `CallableMut`、`CallableOnce` |
| `CallOnce` | `self` 或 `mut self` | `CallableOnce` |

方法名自定，参数数量、泛型、尾部 `env` 参数和返回类型沿用普通方法的规则。

```mml standalone
unit Counter { pub count: i32; }

impl Counter {
    #[operator(CallMut)]#
    pub func next($mut self) -> i32 {
        self->count += 1;
        return self->count;
    }
}

func main() -> i32 {
    var counter = Counter { 0 };
    counter();
    return counter() - 2;
}
```

这里的 `counter()` 等价于 `counter.next()`。用 `$self` 共享借用，用 `$mut self` 独占借用，用 `self` 按值传入。返回引用遵循方法签名上的生命周期契约。

上表的三种约束都要写完整签名，先写返回类型，再依次写参数类型。例如 `F:std::Callable<i32, str>` 接受一个字符串并返回整数，`F:std::Callable<void>` 无参数且无返回值。签名匹配的函数指针满足三种约束。可调用的字段、数组元素和调用结果也能写成 `obj.callback(x)`、`callbacks[i](x)`、`factory()(x)`。

### 解引用与箭头访问

`#[operator(Deref)]#` 绑定接收 `$self`、返回 `$T` 的方法。`#[operator(DerefMut)]#` 绑定接收 `$mut self`、返回 `$mut T` 的方法。两者都允许尾部 `env` 参数，不接受其他参数。`DerefMut` 要求同一个 Unit 同时定义目标类型一致的 `Deref`，声明顺序不限。

```mml
unit Holder<T> { pub item:T; }

impl Holder<T> {
    #[operator(Deref)]#
    pub func read($self) -> $T { return @self->item; }

    #[operator(DerefMut)]#
    pub func write($mut self) -> $mut T { return @mut self->item; }
}
```

`$h` 和 `h->field` 读取时使用 `Deref`。赋值、复合赋值和 `@mut` 使用 `DerefMut`。`h->method()` 依据目标方法的接收者选择读写接口。每个运算符只解一层，例如对 `Holder<Holder<Point>>` 写 `($h)->x`。`Rc` 和 `Arc` 需要先获取守卫。读守卫支持 `Deref`，写守卫和 `MutexRef` 同时支持 `Deref`、`DerefMut`。引用不能比守卫活得更久。

### 下标

`Index` 接收 `$self`，`IndexMut` 接收 `$mut self`。两者都要求一个整数下标，之后可声明任意个 `env` 参数。可写接收者优先使用 `IndexMut`，缺少该重载时使用 `Index`。只读接收者只使用 `Index`。选中的标签有多个候选时必须显式调用方法。方法必须返回值，类型自定。下面的 `t[2]` 等价于 `t.at(2)`，结果遵循普通方法调用的赋值规则。`Vec<T>` 和 `String` 的下标返回引用，读写元素需要显式解引用，例如 `$v[0] = 42;`。两者支持 `==` 和 `+`，向量比较要求元素支持 `==`，拼接要求元素提供 `clone($self)`。

```mml standalone
unit Table { pub x:i32; }

impl Table {
    #[operator(Index)]#
    pub func at($self, i:i32) -> i32 {
        return self->x + i;
    }
}

func main() -> i32 {
    val t = Table{40};
    return t[2] - 42;
}
```

`env` 参数连续放在签名末尾。直接调用可按位置显式传入全部 ENV 实参，也可完全省略，由编译器按名字从当前词法环境查找，再检查类型。部分传入会报错。ENV 参数和块内绑定均不能含有拥有型资源。ENV 块不可嵌套。环境只在当前函数体内生效，函数收到的 ENV 参数可以在自己的函数体内继续作为 ENV 使用。

带 ENV 的重载仅在 `anonymous env(...)` 中可使用运算符写法。普通方法调用可以显式传入全部 ENV 实参。

```mml standalone
unit Point { pub x:i32; }

impl Point {
    #[operator(Add)]#
    pub func add($self, other:$Point, env offset:i32) -> Point {
        return Point{self->x + other->x + offset};
    }
}

func main() -> i32 {
    var point = Point{1};
    val other = Point{2};
    anonymous env(offset = 3) {
        point += other;
    }
    return point.add(@other, 4).x - 12;
}
```

## 8. Unit、初始化列表与字段

`doc` 可以紧贴在函数、interface、宏函数、Unit、Union、Enum 或泛型约束声明之前。每个声明
可以有一个文档块，条目以逗号分隔，允许尾逗号。

```mml standalone
doc {
    summary: "返回两个整数的较大值",
    param @1: "第一个整数",
    param @2: "第二个整数",
    returns: "较大的整数",
}
func max(left:i32, right:i32) -> i32 {
    if (left > right) {
        return left;
    }
    return right;
}

func main() -> i32 {
    return max(3, 5) - 5;
}
```

`param`、`generics`、`member`、`variant` 各按声明顺序从 `@1` 起编号。
有 `self` 的 interface 和类型绑定宏可以用 `param @0` 描述接收者，普通参数仍从 `@1` 起。
类型绑定宏的接收者类型参数是 `generics @1`。可变参数包按签名中的一个参数编号。
`member` 用于 Unit，`variant` 用于 Union，`returns` 用于有返回类型的函数、interface 和宏。条目可省略，重复条目、越界序号以及与声明种类不匹配的条目会报错。
文档保存为独立的紧凑 JSON `.mdoc` 文件，与生成的 `.sym` 同目录。没有文档的
模块省略 `.mdoc`。

以下五个字符串字段适用于所有可写文档的声明，每个字段最多出现一次，不带序号。

| 字段 | 用途 |
| --- | --- |
| `since` | 首次提供该 API 的版本 |
| `deprecated` | 弃用原因，使用时产生警告 |
| `replacement` | 自由文本，仅在弃用警告下以 `help:` 原文显示，不解析或校验符号 |
| `unstable` | 尚未稳定的原因，使用时产生警告 |
| `safety` | 调用者需要满足的安全条件，仅用于说明 |

文档字符串用双引号包围，内部可直接使用英文单引号 `'` 或中文弯引号 `‘’`，无需转义。
LSP 悬停展示这些字段。LSP 和 `mlc check` 在使用位置给出警告。
普通构建不执行文档检查。预编译依赖缺少 `.mdoc` 时无法提供这些警告。

```mml
doc {
    since: "0.5.0",
    deprecated: "Use the checked reader.",
    replacement: "Use 'read_checked()' or ‘read_async()’.",
    safety: "The caller must keep the buffer alive.",
}
func read_byte(buffer:$i8) -> i8 {
    return $buffer;
}
```

```mml standalone
unit Point {
    pub x:i32;
    pub y:i32;
}

func main() -> i32 {
    var point = Point{1,2};
    val inferred:Point = {3,4};
    point.x = inferred.y;
    val reference = @point;
    return reference->x;
}
```

字段按声明顺序初始化，可递归使用 Unit{...} 和数组初始化。
只要有一个字段未声明为 pub，直接聚合初始化就只能在该 Unit 自己的 interface 内进行。外部可以调用可见的构造方法。
这里的 {} 是聚合初始化列表，不是数组字面量、tuple 或匿名作用域。
无显式类型的 {...} 需要预期类型，或作为管道参数组使用。
点号用于本体字段访问，箭头用于引用字段访问。
按值接收的 `self` 和 `mut self` 用 `self.field`，借用接收的 `$self` 和 `$mut self` 用 `self->field`。两种方式都能通过 `self` 访问私有字段，访问其他对象的字段要求 `pub`。
不提供按字段名初始化或字段默认值语法。

## 9. 普通函数、返回与可变参数

```mml standalone
func add(a:i32,b:i32) -> i32 {
    return a + b;
}
func notify(value:i32) {
    return;
}
func main() -> i32 {
    notify(1);
    return add(2,3);
}
```

参数都需要声明类型；有返回类型的 return 必须携带相符值，
无返回类型只能 return;。源码普通函数必须有 body，不支持仅声明的 func f(...);。
C 外部声明来自符号描述文件，不通过无 body 源码函数导入。
可变参数以末尾 ... 表达，例如 `func log(format:$i8,...){...}`；
... 后不能再声明参数。当前不提供源码侧的 va_list / va_arg 读取 API。

## 10. Interface 与 self

所有方法和方法宏绑定都写在 `impl 类型 { ... }` 中。同一类型可以有多个实现块。
泛型类型写作 `impl Vec<T>`，具体类型的特化写作 `impl Vec<i32>`。方法自己的泛型参数写在 `func` 后、方法名前。
文档、属性和可见性分别写在块内对应方法之前。实现块不改变模块可见性。
有接收者的方法通过实例调用，无接收者的方法通过类型名调用，例如 `Counter::create(1)`。

```mml standalone
unit Counter { value:i32; }

impl Counter {
    pub func read($self) -> i32 {
        return self->value;
    }
    pub func increment($mut self) { self->value += 1; }
    pub func into_value(self) -> i32 { return self.value; }
    pub func create(value:i32) -> Counter {
        return Counter{value};
    }
}
func main() -> i32 {
    var counter = Counter::create(1);
    counter.increment();
    val observed = counter.read();
    return counter.into_value() - observed;
}
```

接收者只能出现在第一个参数位置。读取原对象用 `$self`，修改原对象用 `$mut self`。按值接收时，`mut self` 只允许修改传入的本地值。

| 接收者 | 传递方式 | 字段访问 |
| --- | --- | --- |
| `self` | 按值传入，方法内只读 | `self.field` |
| `mut self` | 按值传入，方法内可改本地值 | `self.field` |
| `$self` | 共享借用 | `self->field` |
| `$mut self` | 独占借用，需要可写对象 | `self->field` |

按值方法通过 `a.method()` 调用，遵循普通参数的复制和移动规则。通过 `->` 只能调用借用方法。泛型约束要求接收者形式完全相同，虚表不接受按值接收者。
Interface 可以带普通参数、泛型和返回类型。需要动态分派时，使用[虚表和虚指针](virtual-dispatch.md)。
成员调用不允许作为管道目标，function_get 也不支持取得 Interface 的地址。

## 11. 可见性

| 声明                                            | 默认         | pub          | export                   | api                |
|-------------------------------------------------|--------------|--------------|--------------------------|--------------------|
| Interface                                       | 私有接口     | 单元外可调用 | 模块导出，单元访问仍受限 | 同时 pub 与 export |
| func、unit、union、enum、generic、using、import | 模块内部     | 非法         | 模块导出 / 转导出        | 非法               |
| Unit 字段                                       | 私有         | 允许外部访问 | 非法                     | 非法               |
| global 变量                                     | 当前模块内部 | 非法         | 非法                     | 非法               |

`api` 同时开启 `pub` 与 `export`，声明只写一个可见性关键字。

- 实例方法跨模块调用需要导入其定义模块，且方法必须带 `export` 或 `api`。通过普通对象调用还需要 `pub`，因此跨模块的 `x.f()` 和 `x->f()` 要求 `api`。如果导入方为同一个 Unit 实现了接口，可以通过当前接口的 `self` 调用 `export` 方法。
- 无接收者的关联函数可在本模块通过类型路径调用，跨模块时需要 `export`。导出时，关联类型、参数和返回类型必须对外可见，检查也覆盖引用、数组、函数指针及泛型实参里的类型。
- 泛型函数可以通过已验证的接口约束调用实参类型的方法。若实现定义在另一模块，该实现需要 `api`。
- 导出 Unit 的字段类型必须对外可见。字段本身仍遵循 `pub` 访问规则。Union 可以包含未导出的变体类型，但此时只能在定义模块内按类型进行 `match`。

```mml standalone
export unit Device { value:i32; }
impl Device {
    func new(value:i32) -> Device { return Device{value}; }
    api func read($self) -> i32 { return self->value; }
}
export func answer() -> i32 { return 42; }
func main() -> i32 {
    val device = Device::new(answer());
    return device.read();
}
```

## 12. 管道

表达式中的 `|` 表示管道，优先级低于逻辑或 `||`。在 Union 声明中，`|` 分隔候选类型。
管道是普通调用的语法糖，不创建独立的运行时对象。
单值置于显式参数之前；无类型 {...} 会拆成多个调用参数。可以连续连接。

```mml standalone
func add(a:i32,b:i32) -> i32 { return a + b; }
func twice(value:i32) -> i32 { return value * 2; }
func main() -> i32 {
    val a = 3 | twice;
    val b = 3 | add(4);
    val c = {2,5} | add | twice;
    return a + b + c;
}
```

分别等价于 twice(3)、add(3,4)、twice(add(2,5))。
目标语法为普通路径，可写 module::function；不支持 obj.method 目标。
当前管道没有独立的显式泛型实参语法，可由普通函数调用的泛型推断处理。

### 惰性管道

导入 `std::pipe` 后，可以通过 `using` 直接使用各个操作。构造管道只保存输入和回调，调用 `next()`、执行终端操作或交给容器的 `from_iter` 时开始取值。

```mml standalone
import std;
import std::pipe;
using _ = {std::pipe::map, std::pipe::filter, std::pipe::first}

func main() -> i32 {
    val twice = (n:u64) -> u64 { return n * 2; };
    val large = (n:$u64) -> bool { return $n > 10; };
    val items = std::range(0, 100)
        | map(twice)
        | filter(large)
        | first(5)
        | std::Vec::from_iter;
    // 12, 14, 16, 18, 20
    return cast<i32>($items.at(0)) - 12;
}
```

| 管道操作 | 每次请求一个元素时的行为 |
|---|---|
| `map(f)` | 将上游的 `T` 传给回调，产出回调的返回值。 |
| `filter(f)` | 把 `$T` 传给谓词，直到找到满足条件的元素，原样交出该元素。 |
| `skip(n)` | 首次请求时跳过前 `n` 项。 |
| `first(n)` | 最多交出 `n` 项。数量为零时不访问上游。 |
| `zip(other)` | 先从左侧取值，再从右侧取值，返回 `std::meta::Tuple<A,B>`。任一侧耗尽即停止。右侧先耗尽时，左侧可能多取一项。 |
| `enumerate` | 从 0 开始，产出 `Tuple<u64,T>`，只为实际产出的元素编号。 |
| `chain(other)` | 先用完左侧，再取右侧。两侧产出的元素类型必须一致。 |
| `flatten` | 逐个取出内层的惰性迭代器，依次产出它们的元素，跳过空迭代器。 |

下列终端操作直接消费管道。谓词接收 `$T`，如果元素类型已经是引用，谓词收到的就是引用的引用。

| 操作 | 返回值 | 空输入 |
| --- | --- | --- |
| `find(predicate)` | 第一个匹配的元素，找到即停止 | `None` |
| `any(predicate)` | 任一项满足即返回 `true` | `false` |
| `all(predicate)` | 任一项不满足即返回 `false` | `true` |
| `for_each(callback)` | 按顺序将每个元素 `T` 传给回调，无返回值 | 不调用回调 |
| `fold(initial, combine)` | 从初值开始，逐项计算 `combine(acc, item)`，累积类型可以和元素不同 | 初值 |
| `reduce(combine)` | 用第一项作初值，返回 `Option<T>` | `None` |

例如 `std::range(3, 6) | std::pipe::enumerate | std::HashMap::from_iter` 用索引 0、1、2 作键，值依次为 3、4、5。无额外参数的管道阶段可以直接写函数名。

同时组合两个或更多迭代器可以用 [`std::pipe::group!`](collections-extra.md#多路分组)。每行得到一个扁平的 Tuple，长度由最短的输入决定。

`map` 和 `filter` 接受可重复调用的函数、Lambda 和实现 `CallableMut` 的对象。`Vec::from_iter` 按顺序保存元素，`HashMap::from_iter` 只接受二元 Tuple，重复键保留最后一个值。例如 `keys | std::pipe::zip(values) | std::HashMap::from_iter`。用字面量建表请使用 `std::hash_map!`，旧的 `std::map!` 别名已移除。

自定义迭代器只需要提供公开的 `next($mut self) -> std::Option<T>` 即可满足 `std::pipe::Lazy<T>`。手动调用 `next()` 时用 `var` 绑定迭代器。`range` 按值产出 `u64`，`v.iter()` 产出 `$T`，`v.iter_mut()` 产出 `$mut T`，已有的借用规则仍然适用。如果容器可以直接消费，使用 `v.iter_val()` 按值移出元素。要在保留原容器时复制数字，可以先用 `map` 解引用。`for` 仍遵循原有的迭代接口。

运行 `mlc example lazy-pipes -o lazy-pipes` 可生成完整示例。

## 13. 泛型与约束

### 关联类型

在 Unit 内用 `using` 给类型命名。关联类型不占用字段位置，也不需要在构造时传值。用 `pub using` 允许其他模块通过所属类型访问它。

```mml
generic Readable(T) = interface T {
    using Item;
    func read($self) -> T::Item;
}

export unit<T> Cell {
    pub using Item = T;
    pub value: Item;
}

impl Cell<T> {
    api func read($self) -> T {
        return self->value;
    }
}

func<I:Readable> read(cell: I) -> I::Item {
    return cell.read();
}
```

`Cell<i32>::Item` 就是 `i32`。满足 `Readable` 的类型必须公开 `Item`，并且 `read` 的返回类型要与它一致。即使在同一模块内，私有 `using` 也不能满足该约束。

对类型包做 `I::Item` 投影时，需要用 `all` 要求每一项都公开提供 `Item`。只声明 `I:std::meta::Types` 无法保证这一点。

```mml
generic HasItem(T) = interface T { using Item; }
generic Sources(I:std::meta::Types) = all(I, HasItem);

unit Row<I:Sources> {
    values: std::meta::Tuple<I::Item>;
}
```

投影保留原顺序。例如传入 `Cell<i32>, Cell<bool>` 会得到 `std::meta::Tuple<i32, bool>`。

### 泛型实参推断

有明确的期望类型时，可以保留类型名，省略能唯一确定的泛型实参。函数返回类型、变量声明、赋值目标和已知形参都能提供期望类型。它会继续传给嵌套的字段和数组元素。

```mml
import std;

func make() -> std::Option<std::Vec<i32>> {
    return std::Option { std::Vec::new() };
}
```

这里的 `std::Option` 从返回类型得到 `std::Vec<i32>`，再由这个候选类型确定 `std::Vec::new()` 的元素类型。若多个候选使用同一个泛型模板，需显式写出足以区分它们的参数。推断不会回看后续语句，因此单独写 `var v = std::Vec::new();` 时，之后的 `v.push(1)` 无法补全元素类型。

即使没有调用点，编译器也会检查泛型函数体中的名称、可确定的调用签名和操作所需的能力。方法同时拥有所属 Unit 和方法自己声明的约束。使用 `A(T) || B(T)` 时，只能直接调用两个分支都保证且签名一致的方法。

```mml
generic Readable(T) = interface T { func read($self) -> i32; }
func<T:Readable> read_one(x:T) -> i32 { return x.read(); }

// 没有 Readable 要求，即使不调用 broken 也会报错。
// func<T> broken(x:T) -> i32 { return x.read(); }

func<T> select(x:T, flag:bool) -> T {
    if flag { return x; }
    return x;
}
```

上例的两条返回路径互斥，每条路径只消费一次 `x`。Move 和 Copy 由实例化后的具体类型决定，无需给每个参数手写约束。若同一路径重复按值使用 `x`，传入 `i32` 可以通过，传入已被移走的资源会报错。要在接口上排除资源，可显式要求 `std::utils::Copy`。对一个字段的移动不影响它的兄弟字段，循环还要考虑下一次迭代。

依赖宏展开、实际类型包、具体借用关系或析构行为的错误仍可能在实例化时报告。

方法可以声明常量泛型参数。调用时把编译期常量放在方法名后的尖括号中，普通参数仍放在圆括号中。`.` 和 `->` 都支持这种写法。

```mml standalone
enum Mode { First, Second }
unit Example {}

impl Example {
    pub func<const mode: Mode> pick($self) -> i32 {
        if (mode.value() == Mode::First.value()) { return 7; }
        return 9;
    }
}

func main() -> i32 {
    val x = Example{};
    val p = @x;
    return x.pick<Mode::First>() + p->pick<Mode::Second>() - 16;
}
```

约束可以声明类型参数。使用带参数的约束时显式提供类型实参，例如 `I: std::collection::iter::IterValue<T>`。

```mml
import std::collection;

func<T, I: std::collection::iter::IterValue<T>> current(var iter: I) -> T {
    return iter.get_value();
}
```

当约束要求的方法签名能唯一确定类型时，也可以从实现反推实参。例如 `I:Source<T>` 要求 `next` 返回 `std::Option<T>`，实际返回 `std::Option<i32>` 即可推出 `T` 为 `i32`。`F:std::Callable<R,T>` 同样可以从函数指针或调用运算符推断 `R` 和 `T`。

### 声明与组合约束

用 `generic` 声明约束。第一个参数是待检查的类型，例如 `I:Source<T>` 对应 `Source(I,T)`。约束体是一个表达式，也可以在块中用 `return` 返回。用 `&&` 要求同时满足，用 `||` 表示任选其一。`&&` 优先级更高，可用括号分组，不支持 `!` 取反。

```mml
import std;
import std::meta;

generic Source(I, T) = interface I {
    func next($mut self) -> std::Option<T>;
}

generic Number(T) {
    return std::meta::is_integer(T) || std::meta::is_float(T);
}

generic NumberCell(T) = interface<R:Number> T {
    func get($self) -> R;
    func set($mut self, value:R);
}

generic Addable(T) = interface T {
    #[operator(Add)]# func add($self, other:$T) -> T;
}
```

`interface` 按结构匹配，类型无需登记实现。`NumberCell` 的 `R` 由方法签名推断，读写两处必须是同一种数值类型。普通方法按名称匹配，运算符按标签匹配。签名检查包含接收者、参数、返回类型和引用来源。用 `||` 组合时，只有各分支都保证的方法才能用于反推类型。

写泛型函数时，应让约束覆盖函数体用到的能力。比如 `T == i32 || T == bool` 可以证明 `T` 是 `union Choice = i32 | bool;` 的候选。只要求整数则不够，因为 `i64` 也满足整数约束。即使暂时没有调用，编译器也会在定义处拒绝这种无法证明的转换。具体类型确定后，还会检查实际调用是否满足约束。

### 关联类型与成员约束

```mml
import std;
import std::meta;

generic CopyReader(T) = interface T {
    using Item;
    func read($self) -> T::Item;
} && std::Copy(T::Item);

generic IntItem(T) = interface T { using Item; } && T::Item == i32;
generic CopyFields(T) = all(std::meta::members_of<T>(), std::Copy);
generic Copies(T, Args:std::meta::Types) = std::Copy(T) && all(Args, std::Copy);
```

先用 `using Item;` 要求存在公开关联类型，再在右侧检查它。`==` 要求类型完全相同，保留限定符、引用可变性和资源策略。`all` 对序列中每个类型应用同一约束，空序列满足要求。`members_of` 检查直接成员，包含私有字段，不授予访问权限。

在 `interface` 内也可以用 `using R = 类型;` 给任意类型表达式取局部别名。下面的 `R` 指向 `T::Item`，因此只要求实现者公开 `Item`，无需再声明名为 `R` 的关联类型。

```mml
generic IntReader(T) = interface T {
    using R = T::Item;
    func read($self) -> R;
} && R == i32;
```

别名从声明处开始生效，可用于后续方法、别名和 `&&` 右侧的约束。同一作用域不允许重名。`||` 两侧分别声明，只有两边展开后相同的绑定才能继续使用。右侧可以写 `std::meta::return_of<F>` 或 `std::meta::Tuple<T::Item, bool>` 等类型。即使没有使用别名，嵌套引用的关联类型也必须公开存在。

### 类型谓词

导入 `std::meta` 后可以在约束表达式中调用以下谓词。

| 谓词（省略 `std::meta::`） | 含义 |
|---|---|
| `is_integer(T)`、`is_float(T)`、`is_signed(T)` | 整数、浮点数、有符号数值 |
| `min_bits(T,N)`、`max_bits(T,N)` | 位宽至少或至多为 N |
| `is_unit(T)`、`is_union(T)`、`is_enum(T)`、`is_array(T)` | 判断类型种类 |
| `is_ref(T)`、`is_res(T)` | 判断引用、资源所有权。资源引用可以同时满足两者 |
| `copy_able(T)` | 不按值拥有资源，对应 `std::Copy` |
| `move_able(T)` | 类型支持移动。具体值能否移出仍取决于借用和所在位置 |
| `send_able(T)` | 类型及引用可达的内容不含 `no_send` 资源，对应 `std::Send` |

普通引用自身不拥有资源，因此满足 `std::Copy`。`$mut T` 仍须遵守独占借用规则。

### 调用与构造

普通函数写 `func<T,...> name`，Unit 和 Union 支持 `Name<T,...>` 或 `<T,...> Name`，只能选一个位置声明参数。

普通函数调用优先选择非泛型函数；找到泛型函数且省略实参时，从固定参数推断。
支持泛型参数、引用、数组、泛型 Unit 应用及函数指针签名的递归推断。
同一泛型参数的推断必须一致，不自动做数值合并。已知的返回目标可以补全实参没有确定的类型。
Unit 和 Union 构造可以省略由上下文唯一确定的泛型实参。信息不足时必须显式给出。
推断后仍检查约束；显式与推断调用复用同一具体实例。
关联函数也支持参数推断，如 `Base::swap(@mut a,@mut b)`。类型通过 `using` 引入或转导出后，仍可从实参推断泛型参数。例如 `import std;` 后写 `val s = std::Rc::new(10);`，得到 `std::Rc<i32>`。这不增加函数重载。
泛型参数名称用作运行期值表达式暂不支持，不能把 T 当值或函数使用。

### 尾部类型参数包

导入 `std::meta` 后，用 `T: std::meta::Types` 接收零个或多个类型。一个泛型声明最多有一个类型包，必须放在最后。实例化时，包按原顺序展开到泛型实参列表或函数指针参数列表中。展开后仍需满足目标的参数数量和类型约束。

```mml standalone
import std::meta;
using _ = std::meta::Tuple;

unit<R, T: std::meta::Types> Bind {
    pub callback: func(T) -> R;
    pub args: Tuple<T>;
}

func<T: std::meta::Types> run(b: Bind<i32, T>) -> i32 {
    return b.callback(std::meta::Args(b.args));
}

func add(x: i32, enabled: bool) -> i32 {
    if enabled { return x + 2; }
    return x;
}

func main() -> i32 {
    val b = Bind<i32, i32, bool> { function_get(add), Tuple { 40, true } };
    return run(b) - 42;
}
```

这里 `T` 为 `i32, bool`，回调类型为 `func(i32, bool) -> i32`，`b.args._0` 和 `b.args._1` 分别是保存的两个值。若写 `Bind<i32>`，回调类型就是 `func() -> i32`，参数存储类型为 `Tuple<>`。

类型包本身不占用运行时存储。函数最后一个形参可以写成 `args: T`，其中 `T` 是类型包。调用方直接传入各个值，函数内可用 `Tuple<T> {args}` 一次性捕获它们。已保存的元组可以用 [`std::meta::Args` 展开字段](macros.md#保存和展开异构参数)。

### 枚举特化

用分号声明主模板。普通类型参数放在前面，后面的 `const` 参数必须全部是枚举。带花括号的声明仍是普通定义，即使内容为空。

```mml standalone
enum Mode(i32) { Fast(0), Small(1) }

unit<T, const M: Mode> Buffer;
func<const M: Mode> capacity() -> i32;

unit<T, Mode::Fast> Buffer { pub value: T; }
impl Buffer<T, Mode::Fast> {
    pub func read($self) -> T {
        return self->value;
    }
}
func<Mode::Fast> capacity() -> i32 { return 42; }

func main() -> i32 {
    val b = Buffer<i32, Mode::Fast> { capacity<Mode::Fast>() };
    return b.read() - 42;
}
```

每个实现必须保留普通类型参数和约束，并按顺序写全所有枚举成员。函数的参数类型、返回类型和引用生命周期契约必须与主模板一致。Unit 的不同特化可以有不同的字段和方法。方法跟随同一模块中的 Unit 特化，主模板不能声明方法，方法也不能单独特化。

跨模块使用时，声明模块导出主模板，实现模块导入声明模块并导出对应特化。调用方需要同时看见主模板和选中的实现，可以通过 `export import` 转导出。只导入主模板时不能实例化，也没有默认实现。不同模块提供的同值特化具有独立的类型身份，同时可见时会报冲突。

## 14. Enum

```mml standalone
enum State(i32) { Waiting(0),Running(1),Stopped(2) }
func main() -> i32 {
    val state:State = State::Running;
    // i32: 1
    val raw = state.value();
    match (state) {
        State::Waiting => { return 0; },
        State::Running => { return raw; },
        _ => { return 2; }
    }
}
```

`enum Name(Type)` 指定底层类型，枚举项 `Variant(constant)` 的表达式必须是常量，
且能初始化底层类型。底层可以是整数、浮点、字符串、数组或 Unit 等类型；
大小、对齐和运行时表示采用底层类型，编译期仍保留独立的枚举类型身份。
`Enum::Variant` 直接取值，不是构造调用。`value()` 是零参数内建访问，返回底层类型的右值，不产生函数调用。
枚举项在所属枚举内部保存和查找，不注册为全局值。枚举与底层类型、不同枚举之间不隐式互换。
旧的 `enum Name { A,B }` 写法保留兼容，使用 i32 和从零开始的序号。
值表达式的一阶名称用于变量，多阶名称用于 Enum::Value 或 module::Enum::Value；
函数调用目标与类型位置使用各自的符号查询，不受此值表达式规则限制。

## 15. Union / Variant

```mml standalone
unit<T> Success { pub value:T; }
unit<E> Failed { pub error:E; }
union<T,E> Result = Success<T> | Failed<E>;

func main() -> i32 {
    var result: Result<i32,i32> = Success{42};
    match (value = @mut result) {
        Success => {
            value->value = 43;
            return value->value;
        },
        Failed => { return value->error; }
    }
}
```

普通 Union 用 `union Value = i32 | str | bool;` 声明，至少有两个候选。支持错误传播的二选一类型使用 `union Result<T,E> = T ? E;`。两种写法都保留嵌套 Union 的独立类型。

目标类型已知时，直接成员可以赋给 Union。变量初始化、重新赋值、实参、返回值、聚合字段、数组元素以及有期望类型的 `if` 和 `match` 分支都适用。缺少目标类型时，用 `Value{42}` 显式指定 Union。

每次只注入一层。若 `union Outer = Value | bool;`，可以写 `val x: Outer = Value{42};`，不能写 `val x: Outer = 42;`。选择成员时不做数值提升或引用退化，`i32` 不匹配 `i64`，`$mut T` 不匹配 `$T`。取出成员仍需匹配。

只关心一个候选时，可以用 `if val` 或 `if var`。冒号后写候选类型，绑定只在匹配成功的分支内可见。省略 `else` 等价于空的默认分支。

```mml
union Reading = i32 | bool;

func read() -> i32 {
    var reading: Reading = 40;
    if val n: i32 = @mut reading {
        $n += 1;
    }
    if var value: i32 = reading {
        value += 1;
        return value;
    }
    return 0;
}
```

右侧只求值一次，所有权与 `match` 相同。按值匹配会消耗需要移动的 Union，即使未命中也一样。要保留原值，可用 `@reading` 或 `@mut reading`。这时绑定分别是只读引用或可变引用，`val` 固定绑定，`var` 允许重新赋值。可以接 `else if val`、`else if var` 或普通 `else if`。

泛型函数在定义时就要证明每种允许的输入都能匹配某个成员。显式构造和隐式注入遵守同一条规则。

```mml
union Choice = bool | i32;
generic Accepted(T) = T == bool || T == i32;

func<T:Accepted> choose(x:T) -> Choice {
    return x; // 也可以写 return Choice{x};
}
```

去掉 `Accepted` 约束后，编译器无法排除 `T` 是 `str` 的情况。反过来，若要把 `true` 放进 `Option<T>`，则必须证明 `T == bool`。上面的约束还允许 `i32`，因此不够。
候选类型不允许重复；泛型实例化后重新检查重复。
按值匹配 `match (p = result)` 会对右侧求值一次，按普通赋值规则复制或移动。分支中的 `p` 是载荷本身，可以直接返回。未移出的资源随分支退出而释放，`_` 分支也会释放被忽略的载荷。

```mml
func take(result: std::Result<std::String, i32>) -> std::String {
    match (p = result) {
        std::String => { return p; },
        std::Failure => { return std::String::new(); }
    }
}
```

借用匹配要求单层、非拥有型引用，分支引用继承右侧的可变性。
如果整个 Union 中只有一个候选来自某个泛型模板，分支可以省略该模板的泛型实参。例如上面的 `Success` 表示 `Success<i32>`。若候选同时包含 `Box<i32>` 和 `Box<bool>`，必须显式区分，分支顺序不会消除歧义。
可以穷举所有候选类型，也可以用 `_` 处理其余候选。`_` 分支没有载荷绑定。禁止重复类型、非候选类型和按值绑定。
可以直接传已有 Ref，例如 `match (y = reference)` 或借用接收者方法中的 `match (y = self)`；也可用 @object / @mut object 借用已有对象。
借用分支的绑定仅在本分支可用，不获得资源所有权；不能移出资源、逃逸引用或在借用期间替换整个 Union。
Union 支持 Interface，但不支持 C ABI。
任一候选含资源时，Union 成为 move-only，析构只处理活跃 tag。
更详细的布局规则见 [Union 文档](../compiler/variant-design.md)。

## 16. 函数指针

```mml standalone
func max(a:i32,b:i32) -> i32 {
    if (a > b) { return a; }
    return b;
}
func<T> identity(value:T) -> T { return value; }
func apply(f:func(i32,i32)->i32) -> i32 { return function_call(f,4,7); }
func main() -> i32 {
    val pointer:func(i32,i32)->i32 = function_get(max);
    val specialized = function_get<u32>(identity);
    val result = function_call(specialized,cast<u32>(42));
    if result != 42 { return 1; }
    return apply(pointer);
}
```

function_get(name) 显式取得普通函数地址，不需 import；不允许直接把函数名称当值。
function_get<T1,T2>(name) 按顺序实例化泛型函数，实参必须完整且具体。
类型语法只写参数类型，不写参数名；无返回值为 func()，... 只能在末尾。
签名可递归嵌套，并用于返回值、Unit 字段、数组和 Union 候选。
当前 using 只接受路径目标，using Callback = func(i32)->i32; 尚不可用。
func(T)->T 中的泛型随外层声明实例化，也参与泛型函数调用推断。
类型身份由参数、返回类型、可变参数标志和 ABI 决定，不包含函数名称。
显式 func(...) 类型为内部 ABI；C ABI 指针可从外部函数自动推断，但不能赋给内部 ABI 类型。
间接调用可以写成 `pointer(args...)` 或 `function_call(pointer, args...)`，签名中的参数全部按位置显式传入，包括 ENV 参数。
支持相同签名的复制和赋值。不支持 null 函数指针、算术或值 match。
不能取得 Interface、cast、alloc 等编译器内建函数的地址。

### 匿名函数

匿名函数直接产生函数指针。参数和返回类型沿用普通函数的写法，省略返回类型表示无返回值。函数体不能捕获外层局部变量。需要保存参数时，用 `std::lambda` 将元组中的值绑定到前几个参数。

```mml standalone
import std;

func main() -> i32 {
    val scale = 2;
    val linear = std::lambda(
        (a: i32, b: i32, x: i32) -> i32 { return a * x + b; },
        std::tuple!(scale, 3)
    );
    return linear(10) - 23;
}
```

### 错误传播与后缀 `?`

用 `= 左侧 ? 右侧;` 声明支持传播的二元 Union 或 Enum。左侧表示继续，右侧表示提前返回。用 `|` 声明的普通 Union 和花括号 Enum 即使只有两个变体也不能使用 `?`。传播标记由声明语法生成，不能手写属性开启。

```mml
import std;

union Input = i32 ? std::Failure<str>;
enum Status(i32) = Ready(7) ? Failed(9);

func positive(input: Input) -> std::Result<bool, str> {
    val n = input?;
    return n > 0;
}

func check_status(s: Status) -> Status {
    val ready = s?;
    return ready;
}
```

`input?` 只求值一次，按消费匹配的规则取出载荷。成功时得到 `i32`，失败时将原来的 `std::Failure<str>` 移入返回容器并立即返回。两个 Union 可以有不同的名称和成功类型，失败类型必须完全一致，不做数值提升。Enum 则要求当前函数返回同一 Enum，成功时表达式的值仍为该 Enum。

标准库的 `Result<T, E>` 定义为 `T ? Failure<E>`，`Option<T>` 定义为 `T ? None`。当返回类型已确定时，可以直接 `return value;` 或 `return std::Failure{error};`。消费匹配时使用 `T` 分支取得成功值。对返回这两种容器的调用写 `read()?` 即可取得成功值，无需再调用 `unwrap()`。

## 17. 控制流与作用域

`if` 和 `while` 的条件必须是 `bool`。`if`、`while`、`match` 都可省略外层括号。
条件中直接构造聚合值时，使用括号分组，例如 `if (Point{1, 2}.valid()) { ... }`。

`if`、`match` 和 `anonymous` 可以作为表达式使用。块末尾不带分号的表达式就是该块的值。
`match` 的分支也可以直接写表达式。按值和借用匹配都可使用这种写法。

```mml
func classify(x:i32) -> i32 {
    val sign = if x < 0 { -1 } else if x == 0 { 0 } else { 1 };
    return match sign {
        0 => 0,
        1 => anonymous { val n = x + 1; n },
        _ => { return -1; }
    };
}
```

需要结果时，`if` 必须有 `else`，`match` 必须覆盖所有可能。每条能走到块末尾的路径都要给出值。
`return`、`break` 和 `continue` 离开的路径不提供结果。若所有路径都离开，则不能用作值。
有预期类型时，各分支按该类型检查。否则首个产生值的分支确定类型，之后按普通赋值规则转换。
常量表达式会检查所有分支，只求值命中的分支。引用不能比它指向的分支局部变量活得更久。

else if 自动等价于 else { if (...) {...} }。
作用域内变量不向外泄露；独立作用域使用 anonymous {...}，不能裸写 {...} 当语句。

```mml standalone
import std;

func main() -> i32 {
    var total = 0;
    for i in std::range(cast<u64>(0), cast<u64>(5)) {
        if i == 1 { continue; }
        else if i == 4 { break; }
        else { total = total + cast<i32>(i); }
    }
    while total < 10 { total = total + 1; }
    anonymous {
        val extra = 2;
        total = total + extra;
    }
    return total;
}
```

`std::collection::iter::Iter` 只要求两个公开方法，分别是 `has_next($self) -> bool` 和 `to_next($mut self)`。每种 `for` 写法在此基础上只要求一个取值方法。

| 写法 | 对应约束 | 取值方法 | 循环变量 |
| --- | --- | --- | --- |
| `for e in iter` | `IterValue<T>` | `get_value('$mut self) -> 'T` | 值 |
| `for $e in iter` | `IterRef<T>` | `get_ref('$self) -> '$T` | 只读引用 |
| `for $mut e in iter` | `IterMut<T>` | `get_mut('$mut self) -> '$mut T` | 可写引用 |

标量区间按值迭代。`Vec.iter()` 提供共享引用，`Vec.iter_mut()` 支持只读和可写引用，`Vec.iter_val()` 消费容器并逐项移出值。按值循环不会自动克隆元素。自定义迭代器要支持可写循环，必须单独实现 `get_mut($mut self)`。即使 `get_ref()` 返回可写引用，`for $e` 中的 `e` 也只能读取。

导入 `std` 后，可以用 `std::range(start, end)` 或 `std::range_step(start, end, step)` 创建 `RangeIter`。参数都是 `u64`，区间左闭右开。步长为零时区间为空。迭代器表达式只求值一次。循环绑定只在循环体内可见，`continue` 会前进到下一项。
手动使用按值游标时，`get_value()` 取走当前项，`to_next()` 推进。两次取值之间必须推进一次。标准库的按值迭代器在当前位置已取走或耗尽时调用 `get_value()` 会中止。合法的整数 0 仍然是一个元素。`next()` 一次完成取值和推进，耗尽后返回 `None`。容器差异和示例见[集合迭代](collections-extra.md#选择迭代方式)。

`for` 的步长由迭代器提供。没有 C 三段式循环语法。
break / continue 必须位于循环内；match 不会因此成为独立可 break 的循环。
return 只能位于函数或 Interface 内。

### 普通值 match

```mml standalone
func classify(value:i32) -> i32 {
    const one = 1;
    match (value) {
        one => { return 10; },
        2 + 1 => { return 30; },
        _ => { return 0; }
    }
}
func main() -> i32 { return classify(3); }
```

`bool` 不允许使用 `match`，请使用 `if/else`。`str` 按字符串内容匹配。普通 `match` 的 case 必须为同类型编译期常量。多个候选值要分开写，不能用 `1 | 2` 合并。枚举的所有值均已覆盖时可以省略 `_`，其他普通 `match` 仍需要一个 `_` 分支。分支用逗号分隔。
分支是独立作用域，不发生 C switch 的 fallthrough。
可求值的常量 if / match 仅生成选中分支；恒假的 `while` 可消除。
不能安全展开的常量或未知条件保留运行期控制流，目前不做循环展开。

## 18. Res、move 与自动析构

### 自定义资源策略

用 `resource` 声明底层句柄类型、空值和释放函数。下面的示例打印关闭的文件句柄，句柄 0 有效，-1 表示无资源。

```mml standalone
import std;

resource File: i32 {
    null = -1;
    deconstruct = close(self);
}

func close(fd: i32) {
    std::println!("closed={}", fd);
}

func consume(owner: res<File>) {}

func main() {
    val a: res<File> = 0;
    val b: res<File> = a;
    consume(b);
}
```

显式声明的局部变量可从底层句柄接管所有权。调用者负责保证不会重复接管同一个外部句柄。移动把原槽位置为空值，析构跳过空值。释放函数接收底层值本体，可返回 void 或整数，返回的状态码会被丢弃。包含资源的 Unit、数组和 Union 继承移动语义，Union 只清理活跃分支。

泛型策略接受一个类型参数，匹配模式为 `T`、`$T` 或 `$mut T`。实际句柄必须是整数或普通引用。使用 `res<策略, 句柄类型>` 指定具体类型。

```mml standalone
resource<T> Handle: $T {
    null = null;
    deconstruct = release<T>(self);
}

func<T> release(ptr: $T) {
    // 此处调用外部资源的释放接口
}

func consume(owner: res<Handle, $i32>) {}

func main() {
    val sample = 42;
    val handle: res<Handle, $i32> = @sample;
    consume(handle);
}
```

每个自定义资源管理一个句柄。内建的 `Mem` 管理动态数量的元素，`res<Mem, $mut i32>` 可简写为 `res<$mut i32>`。分配含资源的元素时使用 `std::mem::null_alloc<T>(count)`，按策略递归初始化空值。普通字段补零，Union 的空状态为 tag 0。空状态允许直接析构，读取普通引用前仍需写入有效地址。

### 内存操作授权

调用 `std::mem` 需要导入模块并获得授权。给普通函数或单个 Interface 添加 `#[unsafe]#` 即可授权函数体。也可以在导入 `std::meta` 后给 Unit 派生 `std::meta::Unsafe`，授权定义该 Unit 的模块内的所有实例方法和静态方法。泛型实例沿用定义处的授权，其他模块的扩展方法需要单独授权。

```mml standalone
import std::meta;
import std::mem;

unit<T> Buffer : std::meta::Unsafe {
    data: res $mut T;
}

impl Buffer<T> {
    pub func new(count: u64) -> Buffer<T> {
        return Buffer<T>{std::mem::null_alloc<T>(count)};
    }

    pub func first($self) -> T { return self->data[0]; }
}

func main() -> i32 {
    val buffer = Buffer<i32>::new(4);
    return buffer.first();
}
```

调用已授权的函数不要求调用方具有权限，也不会把权限传给调用方。宏展开后的内存操作由所在函数授权。该授权不关闭类型、移动或其他安全检查。

```mml standalone
import std::mem;

unit Buffer { pub memory:res $mut i32; }

func consume(memory:res $mut i32) -> i32 {
    memory[0] = 42;
    return memory[0];
}
#[unsafe]#
func main() -> i32 {
    val first:res = std::mem::alloc<i32>(4);
    first[0] = 1;
    // 普通只读 Ref，不转移资源
    val borrowed = first;
    val observed = borrowed[0];

    val second:res = std::mem::alloc<i32>(1);
    // 所有权转移；second 失效
    val moved:res = second;
    // 传参继续转移；moved 失效
    val result = consume(moved);

    val third:res = std::mem::alloc<i32>(1);
    // 资源成员令 Buffer 为 move-only
    val buffer = Buffer{third};
    // 裸 res 也可承接资源聚合类型
    val owner:res = buffer;
    owner.memory[0] = observed;
    // 剩余资源按作用域逆序自动清理
    return result + owner.memory[0];
}
```

res $T / res $mut T 拥有分配；普通 Ref 不拥有。
局部声明的 :res 从右侧推断完整资源类型，不允许用于函数签名或从普通 Ref 获得所有权。
已有直接 Res 未显式声明 res 时创建普通只读 Ref；临时 Res 必须由明确所有者承接。
函数的 Res 参数、返回值、资源聚合初始化和赋值按预期资源类型转移所有权。
move 后将源槽位恢复为策略规定的空值。任一可达分支移动后未重新赋值，汇合后禁止继续使用。
`global val` 可以直接或间接持有资源。资源及其字段不能被移出，全局资源在程序退出时不会自动析构。编译期常量不能持有资源。分配包含资源的动态数组时使用 `null_alloc`。要手动管理一个已初始化的对象，见下文的 `unsafe_create` 和 `unsafe_delete`。

退出作用域、return、break、continue 自动逆序清理。
Unit 和固定数组递归析构资源成员；Union 只析构活跃候选。
用 `resource` 的 `deconstruct` 指定释放函数。普通引用离开作用域时不会销毁所指对象。

### 借用与生命周期

移动、生命周期和借用检查始终开启。引用不能比它指向的对象活得更久。即使把引用放进结构体、数组或返回值中，也不能借此延长原对象的寿命。例如，不能把局部变量的引用写进调用方传入的对象，让它在函数返回后仍可被使用。

无参函数可以返回全局值的引用。函数即使接收了引用参数，也不能返回另一个局部变量的引用。若不同分支返回不同来源的引用，每个来源都必须在返回后仍然有效。通过 `unsafe` 构造或从 FFI 取得的外部地址，需要自行保证在使用期间有效。

共享引用允许并行读取。独占引用有效期间，访问同一位置必须经过该引用或从它派生的引用。借用通常在最后一次可能使用后结束，可以早于变量离开作用域。

当 `data` 是引用字段时，`return self->data;` 直接转发已有引用。写成 `return @self->data[0];` 或 `return @mut self->data[0];` 会重新借用元素。新引用的使用期不能超过接收者和底层数据各自的有效期。例如，通过锁守卫重新借用的数据只能在持有守卫期间访问。

如果方法取出的是对象中保存的引用，该引用可以比临时对象活得更久。例如下面的 `p` 指向向量元素。使用 `p` 之前不能再次调用 `v.push`，因为扩容可能使元素地址失效。

```mml
var v = std::Vec<i32>::new();
v.push(1);
val p = v.get_mut(0).unwrap();
$p = 2;
v.push(3);
```

```mml standalone
func identity(p: $i32) -> $i32 { return p; }

func main() -> i32 {
    var x = 1;
    val p = identity(@x);
    val before = $p;
    x = 2;
    return x - before - 1;
}
```

这里 `p` 仍指向 `x`。把 `x = 2` 移到 `val before = $p` 前面会产生借用冲突。若函数可能从两个参数中任选一个返回，使用结果期间必须同时保证两个可能的来源都有效。

给可变方法传参时，可以先读取接收者并算出独立的值，例如 `v.push(v.len())`。如果参数本身仍借用接收者，例如 `s.append(s.view())`，调用时就会发生冲突。通过地址或 FFI 构造引用时，还需自行遵守[独占借用约定](cli.md#独占借用)。

#### 返回引用的槽位契约

来源摘要（Source Summary）描述返回值可能借用哪些输入。调用者据此判断哪些输入仍然被借用。槽位编号不表示时间长短，也不规定析构顺序。

函数签名中完全没有 `'` 时，调用方把每个输入引用都视为每个返回引用的可能来源。即使函数体只返回第一个参数，第二个参数的借用也会持续到结果的最后一次使用。要缩小这个范围，可以在类型前加 `'`。

```mml standalone
func first(a: '7 $i32, b: '3 $i32) -> '7 $i32 {
    return a;
}

func main() -> i32 {
    val x = 10;
    var y = 20;
    val p = first(@x, @y);
    // p 不依赖 y
    y = 30;
    return $p + y;
}
```

这里把 `return a;` 改成 `return b;` 会报错。一旦签名中出现标记，只有标记过的输入位置能为标记过的返回位置提供引用。**未标记的返回引用必须独立于所有输入**。例如 `func lookup(key: '$i32) -> $i32;` 可以返回全局对象的引用，不能返回 `key`。局部变量的地址始终不能逃逸。

槽位使用非负十进制编号，可以不连续。裸 `'` 等价于 `'0`，无需提前声明。上例的返回值只能来自槽位 7，槽位 3 不参与返回。每个返回槽位都必须在输入中出现。多个输入使用同一槽位时，该槽位的每个输出都可能来自其中任意一个。对于 `func choose(a: '$mut i32, b: '$mut i32) -> '$mut i32;`，结果存活期间两个输入都保持独占借用。标记不改变引用的读写权限。

同一位置只能标一个槽位。数组、Unit、Tuple 和 Union 只能整体标记，不能在元素或泛型实参上拆分槽位。槽位只在函数签名中生效，不能标在字段或局部变量声明上。

| 写法 | 关联位置 |
| --- | --- |
| `'$self`、`'$mut self` | 方法接收者的引用 |
| `'$$i32`、`$'$i32` | 分别标记外层、内层引用 |
| `'0 $'1 $i32` | 外层引用属于槽位 0，内层引用属于槽位 1 |
| `'7 Pair<$i32, $i32>`、`'7 [$i32: 2]` | 聚合中包含的全部引用共用槽位 7 |
| `'View`、`'T` | 整个类型中包含的引用。若实例化后的类型没有引用，该位置不产生借用 |

函数指针也可以写成 `func('$i32, $i32) -> '$i32`。能赋给它的函数必须保证返回值不依赖第二个参数。反过来，示例中的 `first` 可以赋给 `func($i32, $i32) -> $i32`，此后通过该指针调用时会同时借用两个参数。泛型方法要求和虚表也遵循这个方向，具体实现允许的来源不能超出声明范围。外部函数的实现者负责保证其声明成立。

每个嵌套函数指针都有自己的编号空间。`func('7 $i32,'3 $i32)->'7 $i32` 与 `func('0 $i32,'1 $i32)->'0 $i32` 表示相同的契约。若改成返回 `'1 $i32`，来源变为第二个参数，两个签名就不能互换。

接收者的前置标记区分引用层级。`'$self` 和 `'$mut self` 表示借用接收者本身，例如返回容器元素的地址。`$'self` 和 `$mut 'self` 表示返回接收者中已保存的借用，例如 `next($mut 'self) -> 'Option<$T>` 返回原集合的元素引用。后者不能用于返回接收者自身字段的地址。

### 参数写回

前置 `'` 描述返回值的来源。后置 `'` 标记可能被保存的来源参数，后置 `*` 标记接收借用的可变引用参数。前后两套编号独立，省略编号等于 0。同一写回组可以有多个来源，必须恰好有一个目标。

```mml
unit Out { pub value:$i32; }

func put(out:$mut Out*, v:$i32') {
    out->value = v;
}

impl Out {
    pub func set($mut self*, v:$i32') {
        self->value = v;
    }
}

func put_two(a:$mut Out*1, b:$mut Out*2, x:$i32'1, y:$i32'2) {
    a->value = x;
    b->value = y;
}
```

调用 `put(@mut out, @x)` 后，检查器将 `x` 追加到 `out` 的可能来源中。该关系针对整个目标，条件写入也会保留旧来源。若 `x` 已离开作用域，再使用借用就会报错。函数体不能保存自身的局部借用或来自未声明参数的借用。转发写回的函数也需要声明相应关系。

不推荐在调用后仅覆盖某个字段，就依赖该操作解除跨函数写回产生的借用。写回契约只描述参数之间的关系，不单独表达字段路径。例如，调用 `put(@mut out, @x)` 后，即使执行了 `out.value = @y`，只要后续仍会读取 `out.value`，检查器就可能继续认为 `x` 被借用。需要明确结束这项借用时，可以重新赋值整个 `out`，或直接在调用方对字段赋值。

函数指针如 `func($mut Out*, $i32')` 同样包含写回契约。不能把有写回效果的函数赋给省略这一效果的函数指针。

### Rc 和 Arc 共享所有权

`import std;` 后，单线程共享用 `std::Rc<T>`，跨线程共享用 `std::Arc<T>`。两者都从一个强引用开始。`clone()` 增加一个持有者，不要求 `T` 实现克隆。赋值和按值传参转移所有权，不增加计数。最后一个持有者释放时，值会自动析构。

```mml standalone
import std;

func main() -> i32 {
    val a = std::Rc<i32>::new(42);
    anonymous {
        val b = a.clone();
        if (a.strong_count() != 2 || $b.get() != 42) { return 1; }
    }
    if (a.strong_count() != 1) { return 2; }
    return 0;
}
```

运行 `mlc example shared-owners` 可查看如何在本线程克隆 `Rc`，再把一个 `Arc` 副本交给工作线程。

所有副本共享借用状态。同一时间可以有多个读守卫，或一个独占的写守卫。持有多个副本仍可申请写入。四个方法都不会等待其他守卫释放。

| 方法 | Rc 成功时的守卫 | Arc 成功时的守卫 | 借用冲突 |
| --- | --- | --- | --- |
| `get()` | `RcRef<T>` | `ArcRef<T>` | 终止程序 |
| `try_get()` | `Option<RcRef<T>>` | `Option<ArcRef<T>>` | `None` |
| `get_mut()` | `RcRefMut<T>` | `ArcRefMut<T>` | 终止程序 |
| `try_get_mut()` | `Option<RcRefMut<T>>` | `Option<ArcRefMut<T>>` | `None` |

```mml
val a = std::Rc::new(40);
val b = a.clone();
anonymous {
    var writer = b.get_mut();
    $writer += 2;
    // 这里 a.try_get() 返回 None。
}
std::println!("{}", $a.get()); // 42
```

守卫持有一份强引用，析构时归还借用并释放该强引用。从守卫取出的引用不能比守卫活得更久。读写借用与持有者数量分开计数，`strong_count()` 包含存活的守卫。跨线程传递使用 `Arc`，其引用计数与读写借用状态通过原子操作维护。`strong_count()` 只反映读取瞬间的状态。当前没有弱引用，强引用环不会自动释放。

在 `resource` 中设置 `no_send = true;` 可将资源限定在当前线程。省略时默认为 `false`。调用返回 `#[async]#` 类型的函数或方法时，所有实参（包括接收者）和返回值都不能包含这类资源或其引用。检查会递归进入数组、结构体和 `Arc` 等包装类型。`std::thread::spawn` 也遵循这条规则。`Rc` 的资源策略启用了此限制，`Arc` 自身没有启用。

```mml
resource LocalHandle: i32 {
    null = -1;
    no_send = true;
    deconstruct = close(self);
}
```

### 引用提升为资源

引用类型的句柄只能在取得引用时直接绑定为 `res<策略>`。先保存为普通引用、再用变量或字段提升会报错。内置 `Mem` 不接受裸引用提升。自定义策略的 `ffi` 选项控制直接初始化的来源。

| 策略 | 普通取址或普通函数返回的引用 | 外部函数直接返回的引用 |
|---|---|---|
| `ffi = false;`（默认） | 允许 | 拒绝 |
| `ffi = true;` | 允许 | 允许 |
| `ffi = only;` | 拒绝 | 允许 |

`ffi` 只检查这一次初始化。先写 `var p = c_std::lib::malloc(32);`，再写 `var owner:res<Buffer> = p;`，即使 `ffi = true` 也会报错。`mlc example ffi-resource` 展示了正确绑定和移动的完整程序。

三种策略都允许空值初始化和同类型资源移动。整数句柄不受该选项影响。只有在外部函数确实转移所有权时，才应由资源接管返回值。

```mml standalone
import c_std::io;

resource File: $mut i8 {
    null = null;
    ffi = only;
    deconstruct = close(self);
}

#[unsafe]# func close(p:$mut i8) { c_std::io::fclose(p); }

func consume(file:res<File>) {}

#[unsafe]# func main() {
    val file:res<File> = c_std::io::fopen(const_c_str("data.txt"), const_c_str("rb"));
    consume(file);
}
```

## 19. 内建调用与 C IO

| 调用                        | 用途                          | 是否需 import    |
|-----------------------------|-------------------------------|------------------|
| cast<T>(value)              | 仅限基本类型之间的显式转换       | 否               |
| const_c_str("text")         | 静态只读 C 字符串，自动追加零 | 否               |
| function_call(pointer, args...) | 显式间接调用 | 否 |
| function_get(name)         | 普通函数地址                  | 否               |
| function_get<T,...>(name)  | 泛型函数实例地址              | 否               |
| `std::mem::get_addr(ref)` | 取得引用或函数指针的地址，按目标位宽返回 u32 或 u64 | import std::mem; |
| `std::mem::address<T>(addr)` | 从地址取得可变引用 | import std::mem; |
| `std::mem::unsafe_create(value)` | 分配并构造一个对象，返回普通可变引用 | import std::mem; |
| `std::mem::unsafe_delete(ptr)` | 析构并释放单个对象 | import std::mem; |
| `std::mem::alloc<T>(count)` | 分配未初始化的数组，返回资源所有者 | import std::mem; |
| `std::mem::null_alloc<T>(count)` | 分配数组，普通字段清零，资源字段使用各自的空值 | import std::mem; |
| std::mem::dealloc<T>(owner) | 消耗并释放 Res                | import std::mem; |

`cast` 不支持引用之间、引用与整数之间或函数指针与整数之间的转换。使用地址时，调用者负责保证对齐、访问权限和生命周期。

```mml standalone
import std::mem;

unit Body { pub value:i32; }

#[unsafe]#
func main() -> i32 {
    val p = std::mem::unsafe_create(Body{42});
    val n = p->value;
    std::mem::unsafe_delete(p);
    return n - 42;
}
```

`unsafe_create` 移入已有对象时也会转移其资源成员的所有权。`unsafe_delete` 会先析构这些成员，再释放对象。见 `mlc example unsafe-object`。返回的引用不会自动释放对象。只能用原始指针调用一次 `unsafe_delete`，之后所有指向该对象的引用都失效。

alloc 是低层内存分配，不初始化元素；调用方须先写入再读取。
分配失败、负数数量或分配字节数溢出时直接终止程序，不展开栈，也不运行 RAII 清理。
这不是有容量检查的安全动态数组，也不提供可恢复的 try_alloc 接口。
通常依靠自动析构即可；显式 dealloc 后不能再使用所有者，不会重复自动释放。

```mml standalone
import std::mem;
import std;

#[unsafe]#
func main() -> i32 {
    val memory:res = std::mem::alloc<i32>(1);
    memory[0] = 42;
    std::println!("value={}", memory[0]);
    std::mem::dealloc<i32>(memory);
    std::println!("done");
    std::println!("");
    return 0;
}
```

当前 c_std::io 提供 printf、scanf、puts、putchar、getchar 以及文件 I/O 等声明；完整模块与限制见 [c_std](c_std.md)。
格式字符串、可变参数正确性及目标 CRT 的可用性由调用者负责，不能代替类型安全的格式化库。
输入接口仍依赖目标 CRT；普通输出推荐使用 std::println!。

```mml standalone
import c_std::io;
import std;
#[unsafe]# func main() -> i32 {
    var number = 0;
    val scanned = c_std::io::scanf(const_c_str("%d"),@mut number);
    val character = c_std::io::getchar();
    std::println!("read={} number={} char={}", scanned, number, character);
    return 0;
}
```

scanf 返回成功赋值项数；getchar 的整数返回值保留 EOF 表达空间。
实际输入程序应处理失败与 EOF，这里只展示调用语法。

## 20. Import、using 与模块路径

import 使用模块路径，不是文件字符串；例如 import std::mem;、import c_std::io;。
import module; 后使用 module::symbol，不把所有名称自动展开进本地作用域。
当前目录优先于配置的库目录；目标 triplet 目录优先，无匹配时可回退 universal，
后者主要服务于无源码的声明模块。库搜索设置不是语言语法，详见 CLI 文档。

跨文件示例：

```text
// math.mml
export func twice(value:i32) -> i32 { return value * 2; }

// main.mml
import math;
func main() -> i32 { return math::twice(21); }
```

export import module; 转导出依赖的可搜索符号，例如第三个文件导入桥接模块后，
仍以原模块的限定名称访问符号。源码循环依赖由构建端拒绝。
不允许通过 import 取得其他模块的全局变量。

using 为类型或符号指定别名。也可以用枚举类型的别名访问枚举项。
别名查询优先级低于实际符号；不能借别名绕过可见性或把 Enum 值变成无前缀名称。

```mml standalone
using Number = i32;
func identity(value:Number) -> Number { return value; }
func main() -> i32 {
    val callback:func(i32)->i32 = function_get(identity);
    return function_call(callback,42);
}
```

用 `_` 省略别名时，取路径最后一个标识符作为名称。花括号内可以列出一条或多条路径，末尾可以保留逗号。

```mml
import std;
using _ = std::String;
using _ = {std::Vec, std::Option,}

func make() -> Option<Vec<i32>> {
    return Option { Vec::new() };
}
```

这三条别名分别等价于 `using String = std::String;`、`using Vec = std::Vec;` 和 `using Option = std::Option;`。在 `using` 前加 `export` 会导出整组别名。两条路径末段同名时，需给其中一条显式起名。目标只能是路径，泛型实参写在使用处。

## 21. Attribute 与 C ABI

属性写在声明和可见性修饰符之前。同组属性用逗号分隔，也可以连续写多组。例如下面的 Windows 实现保留了与其他平台相同的函数签名。

```mml
#[os(windows)]#
#[no_warning]#
func destroy(lock: $mut u64) {}
```

### 内建属性速查

源码可写的内建属性共有 12 个。按名称计数，`c_abi` 在函数和类型上共用，`operator` 的各个标签算同一个属性。

| 属性 | 适用位置 | 用途 |
|---|---|---|
| `#[os(windows)]#` | 顶层声明 | 按操作系统选择声明 |
| `#[arch(aarch64)]#` | 顶层声明 | 按处理器架构选择声明 |
| `#[abi(msvc)]#` | 顶层声明 | 按目标 ABI 选择声明 |
| `#[c_abi]#` | 函数、方法、Unit | 使用 C 调用约定或 C 兼容布局。导出仍需显式写 `export` |
| `#[unsafe]#` | 函数、方法 | 允许在函数体中调用 FFI 和要求 unsafe 的操作 |
| `#[abort]#` | 函数、方法 | 声明调用不会正常返回。实现必须保证这一点，属性本身不会终止程序 |
| `#[interrupt(WWDG_IRQHandler)]#` | [中断处理函数](embedded.md) | 绑定向量表中的处理符号，不能导出或直接调用 |
| `#[operator(Add)]#` | Unit 方法 | 指定算术、比较或下标运算的实现 |
| `#[atomic]#` | Unit、union | 标记原子访问语义。实现者负责并发安全，直接字段读写不会自动成为原子操作 |
| `#[async]#` | 任务类型 | 要求任务在每条离开作用域的路径上完成解锁 |
| `#[unlock]#` | 任务的 `$mut self` 方法 | 完成当前任务的解锁，详见[任务解锁](#任务解锁) |
| `#[no_warning]#` | 函数、方法、`const func`、宏函数 | 关闭本定义的全部警告，在 [Strict](cli.md) 升级前生效。不能单独标注参数，也不会隐藏错误 |

`operator` 支持 16 个标签。括号调用用 `Call`。算术用 `Add`、`Sub`、`Mul`、`Div`、`Mod`，比较用 `Eq`、`NotEq`、`Great`、`Less`、`GreatEq`、`LessEq`，下标用 `Index`、`IndexMut`，解引用用 `Deref`、`DerefMut`。

另有两类属性不计入上表。`#[ffi]#` 由 `mlc symbols` 为外部函数生成，源码不能手写。[Driver 自定义属性](macros.md) 由提供方用 `export attribute` 声明，导入后使用带命名空间的名称，例如 `#[logos::regex("[0-9]+")]#`。

### 按编译目标选择声明

`os`、`arch` 和 `abi` 匹配当前编译目标。一个属性里的多个值满足任意一个即可，多个属性必须同时满足。交叉编译时以目标 triplet 为准。

```mml
#[os(windows), arch(x86_64, aarch64)]#
import system::windows;

#[os(windows), abi(msvc)]#
func platform_code() -> i32 { return 1; }

#[os(linux, macos)]#
func platform_code() -> i32 { return 2; }
```

属性作用于完整的顶层声明，包括导入、别名、函数、接口方法、类型和全局变量。不能用于局部语句、字段或参数。未启用的声明仍需符合语法，但可以引用当前目标没有的模块和类型。同时生效的同名定义仍会报错。

| 条件 | 可选值 |
|---|---|
| `os` | `windows`、`linux`、`macos`、`none` |
| `arch` | `x86_64`、`i686`（别名 `x86`）、`aarch64`、`arm`、`armv7`、`armv7r`、`armv8`、`thumbv6m`、`thumbv7a`、`thumbv7em`、`thumbv7m`、`thumbv8m` |
| `abi` | `msvc`、`gnu`、`musl`、`darwin`、`eabi`、`eabihf` |

例如裸机目标 `thumbv7em-none-eabihf` 可以用 `#[os(none), arch(thumbv7em), abi(eabihf)]#` 匹配。

### 互斥锁

`std::Mutex<T>::new(value)` 接管初值。`get()` 会等待独占访问权，返回 `std::MutexRef<T>`。用 `get_mut()` 修改值，用 `get_ref()` 读取值。

```mml standalone
import std;

func main() -> i32 {
    val counter = std::Mutex<i32>::new(0);
    anonymous {
        var held = counter.get();
        $held.get_mut() += 1;
    }
    val held = counter.get();
    return $held.get_ref() - 1;
}
```

`MutexRef` 离开作用域或提前返回时自动解锁。移动它会一并转移解锁责任，不能将它传到其他线程，也不能让取得的引用比它活得更久。锁不可重入，同一线程再次调用同一把锁的 `get()` 前，应先让上一个 `MutexRef` 离开作用域。

`mlc example mutex` 展示了两个线程在同一把锁下更新两个字段。工作线程需要获取这把锁时，主线程应先释放自己的 `MutexRef` 再调用 `join()`，否则双方可能互相等待。

### 原子整数和工作线程

线程 API 支持 x86_64 和 aarch64 的 Windows、Linux 和 macOS。使用 `std::thread` 时无需手动导入 `system`。

`import std::atomic;` 引入标准库的 `AtomicNumeric<T>`，支持 8、16、32、64 位有符号和无符号整数。可以通过共享引用执行原子操作，普通的 `@mut` 独占规则仍然有效。

标准库从 `std::atomic::intrinsics` 转导出 `Order`、`load`、`store`、`swap`、`fetch_add`、`fetch_sub` 和 `compare_exchange`。自定义原子类型也可以直接 `import std::atomic::intrinsics;` 使用这些操作。

原子操作方法用常量泛型指定 `std::atomic::Order` 内存序，例如 `counter.load<Order::Acquire>()`。可以用 `using Order = std::atomic::Order;` 简写，也可以用 `const` 绑定。运行时变量和整数不能充当内存序。直接调用底层内建函数时，内存序仍放在普通参数列表末尾，例如 `std::atomic::load(@counter, Order::Acquire)`。

| 方法 | 行为 | 允许的内存序 |
| --- | --- | --- |
| `new(value)` | 创建原子整数 | 无需指定 |
| `load<order>()` | 读取 | Relaxed、Acquire、SeqCst |
| `store<order>(value)` | 写入 | Relaxed、Release、SeqCst |
| `swap<order>(value)` | 替换并返回旧值 | 全部五种 |
| `fetch_add<order>(n)`、`fetch_sub<order>(n)` | 原子加减并返回旧值 | 全部五种 |
| `compare_exchange<success, failure>(expected, desired)` | 值相等时替换，总是返回旧值 | 成功序可选五种，失败序见下文 |

`Relaxed` 仅保证原子性，`Acquire` 和 `Release` 分别用于获取和发布，`AcqRel` 兼具两者，`SeqCst` 提供顺序一致性。比较交换失败时只读，失败序不能强于成功序。

| 成功序 | 可用失败序 |
| --- | --- |
| Relaxed、Release | Relaxed |
| Acquire、AcqRel | Relaxed、Acquire |
| SeqCst | Relaxed、Acquire、SeqCst |

例如 `counter.compare_exchange<Order::AcqRel, Order::Acquire>(0, 1)` 返回 0 表示成功。

标记 `#[atomic]#` 后，字段数量、类型、可见性和读写遵循普通规则。实现者自行决定哪些字段标为 `pub`，并负责保证并发访问安全。直接读写字段不会自动变成原子操作。该标记也可用于常量泛型、union 和带 `#[async]#` 的类型。

`std::atomic` 的整数原子操作只访问对象起始位置的 8、16、32 或 64 位整数字段，不会原子地更新整个对象。空类型、union 或起始字段非整数的类型不能直接作为这些操作的存储。多个字段需要独立原子访问时，可以组合多个 `std::atomic::AtomicNumeric<T>`，通过各自的 `load<order>()` 等方法访问。

Windows 上的 `std::fs::read_async` 展示了不创建工作线程的 `#[async]#` 用法。它同步打开文件并查询大小，再用 `ReadFile` 提交重叠读取。系统可以立即完成，也可以在调用方继续计算时完成。运行 `mlc example async-read` 查看完整示例。

```mml
var pending = std::fs::read_async("input.txt");
var answer = 0;
while answer < 42 { answer += 1; }
val text = pending.join().unwrap();
std::println!("{} {}", answer, text.view());
```

每个请求持有独立的文件句柄和缓冲区。调用方必须恰好调用一次 `join()`，它等待完成、关闭句柄并返回 `Result<String, std::fs::Error>`。路径无效和打开失败也通过这个结果报告。一次读取整个普通文件，最大长度为 4,294,967,295 字节，超限或短读返回 `Error::Read`。

`std::thread::spawn` 的第一个参数是工作函数指针，后面按函数声明顺序直接传入零个或多个实参。线程库将实参捕获到元组中，在线程入口展开调用。每个实参和返回值都必须满足 `Send`，输入借用保持到任务解锁。

运行 `mlc example threads` 查看示例。两个线程分别累加 750 和 1250 次，输出 2000。

```mml standalone
import std;
import std::atomic;
import std::thread;


using _ = std::atomic::Order;
using Counter = std::atomic::AtomicNumeric;


func count(counter: $Counter<i32>, limit: i32) -> i32 {
    var i = 0;
    while i < limit {
        counter -> fetch_add<Order::Relaxed>(1);
        i += 1;
    }
    return i;
}


func main() -> i32 {
    val counter = Counter<i32>::new(0);
    var first = std::thread::spawn(function_get(count), @counter, 750);
    var second = std::thread::spawn(function_get(count), @counter, 1250);
    val expected = first.join() + second.join();
    val actual = counter.load<Order::Acquire>();
    std::println!("{}", actual);
    return actual - expected;
}
```

### 任务解锁

`#[async]#` 标记任务类型。用独立局部变量接收任务，在每条离开作用域的路径上对该任务调用一次带 `#[unlock]#` 的 `$mut self` 方法。解锁前不能转移、覆盖或丢弃任务。两个任务分别解锁，完成其中一个不会释放另一个任务的借用。

任务会一直借用输入，直到解锁。共享借用允许继续读，独占借用期间原持有者不能读写。若解锁结果仍引用输入，借用会延续到结果的最后一次使用。

```mml
if (keep_result) {
    task.join();
} else {
    task.abort();
}
```

两条路径都完成了解锁。删掉 `else` 后直接返回会遗漏一次解锁。把 `task.abort()` 移到条件语句之后也不行，因为执行过 `join()` 的路径会重复解锁。

- `join()` 等待线程退出并取回结果。
- `abort()` 请求取消，等待线程退出后丢弃结果。工作线程可通过 `std::thread::cancelled()` 主动响应。如果工作线程一直不退出，调用方也会一直等待。
- 自定义解锁方法必须自行确保后台工作已停止访问输入。编译器检查调用路径，无法验证外部同步操作的实际效果。

线程和原子操作仅用于运行期。

### C 调用约定

```mml standalone
#[c_abi]#
export unit CPoint { pub x:i32; pub y:i32; }

#[c_abi]#
export func add_c(a:i32,b:i32) -> i32 { return a + b; }

func main() -> i32 { return add_c(1,2); }
```

用 `#[c_abi]#` 为 MML 定义的函数指定 C 调用约定，用 `export` 控制外部可见性。`mlc symbols` 给导入的外部函数自动标记 `#[ffi]#`，源码不能手写这个属性。

直接调用导入的 C 函数或通过函数指针调用它，都需要在调用方使用 `#[unsafe]#`，遵循与 `std::mem` 相同的权限规则。全局初始化需要调用 C 时，可在标有 `#[unsafe]#` 的函数中封装调用，再用该函数初始化全局量。
C ABI 函数使用原名，不使用内部模块修饰名。
C ABI Unit 不允许泛型或 Interface；Union 不允许 C ABI。
C ABI 函数不允许泛型，参数中不能出现非 C ABI Unit（包含经 Ref / 数组包装的情况）。

外部 C API 通过 `.sym` 声明元数据显式导入。`mlc symbols declarations.h`
支持受限头文件：完整具名 struct、函数原型、明确宽度整数、浮点和指针等；
不执行预处理，不接受 `#include`、`typedef`、函数体或任意系统头文件。
详细限制见 [C 声明使用](c_std.md)。也可维护声明 TOML，
通过 `mlc symbols declarations.toml` 转换。两种输入都生成 `Object = "None"` 的 `.sym`；
普通 `import` 不直接读取 `.h` 或声明 TOML。源码中不允许无 body 的 C ABI 函数声明，
但允许带 body 的 C ABI 定义。

## 22. 宏与编译期求值

`macro func name!(..., args: std::meta::Args<Constraint>)` 声明异构参数包宏。`macro func<T> name!(args: std::meta::Pack<T>)` 接收同构参数包，可写 `name!<i32>()`。两者都用 `static for` 展开。参数包宏的定义模块需显式导入 `std::meta`。示例、可见性和展开规则见 [宏函数](macros.md)。

`macro<T> func dump!($self)` 声明类型绑定宏。使用 `impl Point { pub func dump($self) = dump!<Point>(); }` 生成普通接口方法。也可以用 `macro unit` 定义可复用的方法集合，在 `unit A: B && C {}` 中应用，集合里的 `dump!()` 自动使用 `A` 作为类型实参。写作 `generic DumpAble(T) = T:DumpUnit;` 时，只要求类型具备集合的全部公开接口，不生成实现。类型绑定宏可在展开时查询 Unit 字段并检查字段类型的约束。见 [类型绑定宏](macros.md#类型绑定宏)。

### 编译期入口

常量函数可以用 `check` 限制输入。可选的 `override` 块只在检查失败时执行，具体规则见[前置检查与自定义诊断](macros.md#前置检查与自定义诊断)。

```mml
import std::ctfe;

export const func checked_square(n:i32) -> i32
    pre valid = n >= 0
    check valid
    override {
        std::ctfe::println!("Expected a non-negative integer");
    }
{
    return n * n;
}
```

一个模块可以定义多个 `export const func`，包括泛型入口。每个入口都必须导出，供其他模块在常量表达式中调用。定义入口的模块不能调用自己的入口。运行期调用和获取入口函数指针都不允许。

例如，`math.mml` 用普通函数实现递归，向调用方提供编译期入口。

```mml
func product(n:i32) -> i32 {
    if (n <= 1) { return 1; }
    return n * product(n - 1);
}

export const func factorial(n:i32) -> i32 {
    return product(n);
}

export const func<T> identity(value:T) -> T {
    return value;
}
```

同目录的 `main.mml` 可以调用这两个入口。

```mml
import math;
global const total = math::factorial(5);

func main() -> i32 {
    const result = math::identity<i32>(total);
    return result - 120;
}
```

入口内部可以使用循环、调用普通函数、读取已求值的 `global const`。普通辅助函数可以使用已折叠的上游求值结果。入口不能递归调用自身，也不能直接调用任何其他 `const func`。

泛型 `const func` 采用**定义处解析**。类型实参涉及的具名类型和约束要求的接口实现，都必须能在函数定义的模块中解析。直接导入、转导出和可见的类型别名都可以让类型可见。依赖模块私下导入的类型仍不可见。仅在调用处提供的接口实现不能满足约束。

即使 `math::width<T>()` 只返回 `size<T>()`，也不能传入只在调用方定义的 `Body` 或 `[Body:2]`。可以把 `Body` 放到双方共同导入的模块中并导出。

跨平台求值时，宿主和目标上的入口参数与返回类型必须严格一致，包括 `val`、`mut str` 等限定。数组长度与元素类型、同名 Unit 的字段名、顺序和类型、同名 Enum 的底层类型与所有变体名和值都要一致。签名不一致会在调用处报错。平台间的对齐和字段偏移可以不同。

例如，在 64 位宿主上为 32 位目标编译时，返回 `u64` 的入口可以直接返回 `size<$i32>()`，结果为 `8`。如果返回的是 `enum Width(u64) { Native(size<$i32>()) }`，两端的 `Native` 分别为 `8` 和 `4`，这次调用会被拒绝。

编译期执行禁止 C FFI、间接调用、访问 `global val`、原子存储访问和构造任意地址。局部引用可以在求值内部使用。输入和结果不能包含指针、引用、函数指针及资源，聚合值也受此限制。`str` 按内容传递。导入 `std::ctfe` 后可以用 `std::ctfe::print!` 和 `std::ctfe::println!` 输出文字。

### 宿主环境

入口在运行编译器的宿主机上执行，使用宿主机的类型布局、对齐和指针宽度。即使目标平台为 32 位，在 64 位宿主机上的入口内求 `size<$i32>()` 仍然得到 `8`。入口内 `std::builtin::host_os()` 返回宿主操作系统，`std::builtin::is_debug()` 始终为 `false`。项目的 Profile 和 `[Safe]` 配置不会改变这些规则。编译期执行始终开启全部安全保护，执行时限见[编译期求值预算](cli.md#编译期求值预算)。

## 23. 尚未提供的语法与边界

不提供隐式捕获闭包、继承、any、async / await、异常语法、用户手写析构、
文本宏预处理、函数重载或可变长度数组对象。
RAII 不是 GC，Ref 不是完整安全指针；指针索引和 C 可变参数仍需调用者处理，分配失败会直接终止程序。
标准库已有 String、format!、print!、println!、Display 和内存接口，以及部分 C 库声明；
不承诺完整 C 标准库、平台 SDK 或成熟标准库覆盖。

故意错误的写法：

```text
// 必须初始化
var uninitialized;
// 数值越界
var overflow:i8 = 300;
// 不可重新赋值
val fixed = 1; fixed = 2;
// 数组必须使用 []
var array:[i32:3] = {1,2,3};
// 条件必须 bool
if (1) {}
// 不允许可变全局变量
global var shared = 0;
// pub 只用于 Interface 或 Unit 字段
pub func ordinary() {}
impl Point {
    // 借用接收者用 self->value，按值接收者才用 self.value
    func bad($self) -> i32 { return self.value; }
}
// 不允许成员管道
value | value.method()
// 使用 function_get(ordinary)
var pointer = ordinary;
// Union 本体不能按值匹配，右侧必须是 Ref
match (payload = object) {}
```

## Vec

`import std::collection;` exposes `std::collection::Vec<T>`. Use `import std;` and `std::Vec<T>::new()` to create one and use the `len()`, `push(value)`, `get(index)`, and `set(index, value)` methods. Indices use `u64` and start at zero. Debug and Default builds
terminate on an out-of-range index. Release callers must supply an index
smaller than the vector length.

The vector uses `std::mem::null_alloc<T>` to initialize its storage, including
resource-owning elements. It expands automatically when pushed past capacity.

`vec.iter()` visits elements in order by value or by read-only reference.
`vec.iter_mut()` also lets you update elements in place with `for $mut`.
Keep the vector alive and finish iterating before calling `push()`.

```mml
for $mut item in values.iter_mut() {
    $item = $item + 1;
}
for $item in values.iter() {
    std::println!("{}", $item);
}
```

## Builtin termination

Import `std::builtin` (also exported by `std`) to use these termination helpers:

```mml
std::eprintln!("{}: invalid index {}", std::builtin::source_location(), index);
std::builtin::abort();
```

`abort()` prints its source file, line and column to standard error and exits with status `-1`. `source_location()` returns the call site's `file:line:column` as a compile-time `str`. `eprint!` and `eprintln!` use the same formatting as `print!` and `println!`, writing to standard error.

`abort()` is allowed inside `const func`. When reached during compile-time evaluation, it stops that evaluation and reports a compilation error.

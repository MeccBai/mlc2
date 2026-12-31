# 宏函数

`mlc example macros` 和 `mlc example type-bound-macros` 分别输出普通宏与类型绑定宏的独立程序。两份源码都可以保存为 `.mml` 后运行。

`macro func` 在编译期展开。宏可以遍历异构参数包，展开后的函数体按普通语义规则检查。标准库的 `std::format!`、`std::print!` 和 `std::println!` 使用这套机制。

```mml standalone
import std;
import std::fmt;
import std::meta;

func emit(label:str, text:std::String) {
    std::println!("{}={}", label, text.view());
}

macro func show_each!(label:str, values: std::meta::Args<std::fmt::Display>) {
    static for value in values {
        emit(label, std::meta::auto_call(value, format));
    }
}

func main() {
    show_each!("item", 42, true, "hello");
    show_each!("unused");
}
```

`static for` 为每个实参展开一次 `emit` 调用。`std::meta::auto_call(value, format)` 选择该实参的格式化方法，返回 `std::String`。第二次调用只传入标签，参数包为空，因此没有输出。

- 定义模块需显式导入 `std::meta`。只调用已导入的宏时，无需额外导入它。
- 宏体中的函数、别名和模块路径在宏定义处解析。实参和绑定左侧的接口签名在调用处解析。宏使用的私有辅助函数和导入不会因此对调用方公开。
- 宏名在定义和调用时都带 `!`。宏可以声明固定参数和返回类型，参数包可省略，若有则必须放在末尾。`Args` 接受异构实参，`Args<约束名>` 逐个检查约束，`Pack<T>` 则要求所有元素共用类型 `T`。
- `static for value in values` 按实参顺序展开循环体，空包展开零次。宏展开后，实参的所有权取决于宏体中的实际操作。
- 变量、字段和数组元素保留调用处的存储位置。只读访问不会移动它们，按值传给消费资源的函数、存入拥有所有权的变量或按值返回时才发生移动。动态下标和产生临时值的调用只求值一次。
- 跨模块使用时，在定义上写 `export macro func`，调用方导入模块后用路径调用。也可以用 `using println = std::println;` 建立别名，再写 `println!(...)`。
- 宏内的局部名称与调用方隔离。宏里的 `return` 结束当前宏展开，调用方继续执行。

```mml standalone
import std;

func main() {
    val items = std::vec!(1, 2, 3);
    std::println!("{} {}", items, items);
    std::println!("{}", items.len());
}
```

## 保存和展开异构参数

`std::meta::Args` 可以接收宏参数，也可以在普通函数和方法末尾接收任意数量的实参。要把这些值留到以后再用，可以用 `std::tuple!` 保存为一个 Tuple，或用花括号直接构造。字段从 `_0` 开始，按实参顺序排列。

```mml standalone
import std;
import std::meta;
using _ = std::meta::Tuple;

macro func pack!(args: std::meta::Args) -> Tuple<args.types> {
    return Tuple(args);
}

func add(a: i32, b: i32) -> i32 {
    return a + b;
}

func main() -> i32 {
    var pair = Tuple<i32, str> { 1, "item" };
    pair._0 = 2;
    val saved = std::tuple!(40, pair._0);
    val copy = pack!(std::meta::Args(saved));
    return add(std::meta::Args(copy)) - 42;
}
```

`args.types` 从参数描述中按顺序提取类型，得到 `std::meta::Types`。类型实参列表必须显式写出这个投影，例如 `Tuple<args.types>` 和 `Group<args.types>`，不能直接传入参数包名。`Tuple(args)` 则将各实参的值保存为一个 Tuple 实例。圆括号形式仅用于参数包。普通值可写成 `Tuple { 1, "item" }`，空包可写成 `std::tuple!()`，对应的类型为 `Tuple<>`。

在函数、可调用对象或宏的实参列表中，`std::meta::Args(saved)` 按顺序传入各字段。字段遵循普通的借用和移动规则。宏展开时需要知道字段数，如果无法从表达式确定，可以先用显式 Tuple 类型声明局部变量。

### 从输入类型到输出类型

用 `mlc example macros -o packs` 可以生成一个完整项目。读 [macros.mml](../../crates/examples/sources/macros.mml) 时，可以跟着 `save!(42, true, "hello")` 看同一组实参在不同位置的写法。

| 写法 | 这一例中的含义 |
|---|---|
| `args.count` | 实参数量为 3 |
| `args.types` | 按顺序取出 `i32`、`bool`、`str` |
| `Tuple<args.types>` | 返回类型为 `Tuple<i32, bool, str>` |
| `Tuple(args)` | 保存三个值，分别通过 `_0`、`_1`、`_2` 访问 |
| `std::meta::Args(saved)` | 在调用位置依次传入三个字段 |

[多路分组](collections-extra.md#多路分组)还要区分**迭代器的类型**和**每次产出的类型**。下面节选自 [std::pipe](../../packages/std/0.6.0/source/std/pipe.mml)。

```mml
generic Source(I) = interface I { using R = I::Item; } && Lazy(I, R);
generic Sources(I:std::meta::Types) = all(I, Source);

export unit Group<I:Sources> {
    pub using Item = Tuple<I::Item>;
    sources: Tuple<I>;
    done: bool;
}
```

`group!` 的返回类型是 `Group<args.types>`。`I` 保存各路迭代器的类型，`all` 逐一检查每路是否能产出自己声明的 `Item`。假设三路分别产出 `i32`、`str`、`u64`，那么一行的类型就是 `Tuple<i32, str, u64>`。使用 `iter()` 时要留意元素可能是引用，需要按值读取时可选 `iter_val()`。

## 前置检查与自定义诊断

`macro func` 和 `export const func` 可以在函数签名后写 `check`。条件必须是编译期可求值的 `bool`。
如果需要复用中间结果，可以先写 `pre 名称 = 表达式`。该绑定在检查、失败处理和函数体内都可见。

```mml
import std::ctfe;
import std::meta;

macro func positive!(n:i32) -> i32
    check n > 0
    override {
        std::ctfe::println!("Expected a positive integer");
    }
{
    return n;
}
```

`positive!(3)` 返回 3，`positive!(0)` 在调用处报错并显示自定义消息。
省略 `override` 时，检查失败会显示默认文案。写了 `override` 就完全替换该文案。
`override {}` 合法，编译仍失败并保留调用位置。

只有检查结果为假时才执行 `override`。块内可以使用编译期参数、局部变量、分支、循环和符合 CTFE 规则的辅助函数。
使用 `std::ctfe::print!` 或 `std::ctfe::println!` 输出诊断消息，失败时无需开启 `--ctfe-out`。
提前 `return` 只能结束诊断，不能让检查通过。条件本身无法求值或类型不正确时，直接报告对应错误。

## 标准库的同构参数包

`import std;` 后可以直接使用 `std::sum!` 和 `std::vec!`。前者从第一个实参开始依次相加，至少需要一个值。后者按元素个数预分配容量，按顺序追加元素。空向量需要显式指定元素类型。

```mml standalone
import std;

func main() -> i32 {
    val total = std::sum!(1, 2, 3);
    val values = std::vec!(1, 2, 3);
    var empty = std::vec!<i32>();
    empty.push(total);
    return $empty[0] - ($values[0] + $values[1] + $values[2]);
}
```

也可以单独导入 `std::utils` 或 `std::collection::vec`，分别调用 `std::utils::sum!` 和 `std::collection::vec::vec!`。`std::utils` 提供 `Integer`、`Float`、`Addable`、`Arithmetic`、`Equatable`、`Comparable`，均可通过 `std` 使用。自定义类型传给 `std::sum!` 时，需要导出类型并提供公开导出的 `Add` 重载。

## 创建哈希表

`std::hash_map!` 按参数顺序插入 `std::Pair<K,V>`。重复的键保留最后一个值。空表需要显式指定键和值的类型。

```mml standalone
import std;

func main() -> i32 {
    val labels = std::hash_map!({1,"first"}, {1,"last"});
    val names = std::hash_map!<i64,str>({1,"one"}, {2,"two"});
    var counts = std::hash_map!<i32,i32>();
    counts.insert(1, 3);
    if (labels.contains_key(1) && names.contains_key(2)) {
        return $counts.get(1).unwrap() - 3;
    }
    return 1;
}
```

非空表可以从每个 `{键,值}` 推断 `K` 和 `V`，所有键值对的类型必须一致。也可以只在宏名后写一次 `<K,V>`，或显式写 `std::Pair{1,"one"}`。

也可以用 `std::HashMap<K,V>::new()` 或 `new_with_cap(n)` 创建空表。`len()` 返回不同键的数量，`get(key)` 和 `get_mut(key)` 分别返回 `Option<$V>` 和 `Option<$mut V>`。查找按值接收键。

整数和 `std::String` 可直接作为键。自定义键需满足 `std::Hashable`，即支持 `==` 并提供 `func hash($self) -> u64`。相等的键必须返回相同的哈希值，哈希值相同的不同键可以共存。

## 泛型宏和同构参数包

`macro func<T>` 声明调用时确定的泛型。可以从固定参数和包内实参推断，也可以在 `!` 后显式给出类型。约束写在类型参数上。包的 `.count` 是编译期元素数，使用 `static for` 按顺序展开。

```mml standalone
import std::meta;

generic Integer(T) = std::meta::is_integer(T);

macro func<T:Integer> sum!(values:std::meta::Pack<T>) -> T {
    static if values.count == 0 {
        return 0;
    } else {
        var total:T = 0;
        static for value in values {
            total += value;
        }
        return total;
    }
}

func main() -> i32 {
    val six = sum!(1, 2, 3);
    val zero = sum!<i32>();
    return six + zero - 6;
}
```

`sum!()` 无法推断 `T`，`sum!(1, true)` 的类型不一致。如果固定参数已经确定了 `T`，也可以省略空包的显式类型。对带有 `Args` 的泛型宏，只需显式传入声明中的泛型参数，异构元素各自推断。

### 同时使用宿主和方法泛型

`macro<T> func<U>` 中的 `T` 由绑定目标确定，`U` 由生成的方法在调用时推断。绑定左侧要重复方法泛型及其约束。绑定时根据左侧签名展开参数包，生成的方法有固定参数个数。

```mml standalone
import std::meta;

unit Counter { pub n:i32; }

macro<T> func<U> first!($self, args:std::meta::Pack<U>) -> U {
    static for arg in args {
        return arg;
    }
}

impl Counter {
    pub func<U> first($self, a:U, b:U) -> U = first!<Counter>();
}

func main() -> i32 {
    val c = Counter{1};
    return c.first(1, 2) - 1;
}
```

## 格式化与编译期输出

宏的固定 `str` 参数需要在展开时能解析为字符串字面量。标准库格式宏还会检查占位符数量。具体用法见 [格式化与控制台输出](formatting.md)。

在 CTFE 中，显式导入 `std::ctfe` 后可用 `std::ctfe::print!(text)` 和 `std::ctfe::println!(text)` 输出单个 `str`。成功求值时用 `--ctfe-out` 显示输出，求值失败时会显示已经写出的内容。

## 类型绑定宏

`std::meta::auto_call(arg, method)` 接受宏参数包或字段反射中的 `Arg`，以及一个零显式参数的实例方法名。它优先查实参原类型，找不到方法时尝试解引用一层。找到方法后按普通接口检查签名、可见性和可变性。

`require_check(type, constraint)` 只检查原类型。`require_ref_check(type, constraint)` 在原类型不满足时再检查解引用一层后的类型。两者都可用在 `static if` 和 `std::meta::assert` 中。宏的约束参数包也接受单层引用适配，普通泛型约束仍严格检查。标准库格式化宏按类型选择显示方法，普通 `Display` 参数使用 `auto_call(arg, format)`。

`std::meta` 提供编译期类型谓词，可用于 `static if` 和 `std::meta::assert`。每个谓词接受显式类型参数，例如 `is_enum<T>()`，也接受反射得到的类型值，例如 `is_ref(member.type)`。

| 谓词 | 返回 `true` 的类型 |
|---|---|
| `is_enum` | Enum |
| `is_unit` | Unit |
| `is_union` | Union，包括 `std::Option<T>` |
| `is_base` | 整数、浮点数和 `bool` |
| `is_ref` | 引用类型，包括显式 `res` 引用 |
| `is_func` | `func(...) -> T` 函数指针类型 |

### 可调用对象的签名

`std::meta::return_of<F, A, B>` 取得用 `A`、`B` 两个实参类型调用 `F` 时的返回类型，`return_of<F>` 表示零实参调用，`std::meta::args_of<F>` 取得参数类型序列，可用在 Tuple 或函数指针参数列表里。签名来自函数指针或 Unit 的 `Call`、`CallMut` 或 `CallOnce` 方法，不包含接收者。两项查询只提取类型，不用于重建生命周期契约。

```mml standalone
import std;
import std::meta;

func<F: std::Callable<std::meta::return_of<F, args.types>, args.types>>
forward(f: F, args: std::meta::Args) -> std::meta::return_of<F, args.types> {
    return f(args);
}

func add(a: i32, b: i32) -> i32 {
    return a + b;
}

func main() -> i32 {
    val pair: std::meta::Tuple<std::meta::args_of<func(i32, i32) -> i32>> =
        std::meta::Tuple { 40, 2 };
    return forward(function_get(add), std::meta::Args(pair)) - 42;
}
```

普通函数的 `Args` 只能放在最后，直接用参数名转发，空包传入零个参数。没有返回值时，`-> std::meta::return_of<F>` 展开为空，`return f(args);` 执行调用后退出。

`return_of` 后面写调用的实参类型。比如 `Call` 接收 `Box<T>` 并返回 `T`，`return_of<Unbox, Box<i32>>` 就是 `i32`。`args_of` 仍查询固定签名，方法泛型需要显式提供。当末尾参数为 `std::meta::Args` 时，仍可用 `return_of` 查询已确定的返回类型。此时参数列表随调用变化，`args_of` 会报错。宏里使用带括号的 `std::meta::args_of<F>()` 遍历参数类型，或把 `std::meta::return_of<F>()` 传给类型谓词。

### 手动绑定参数

`std::lambda(f, tuple)` 将回调和前置参数保存在 `std::Lambda` 中。每次调用先传入 Tuple 的字段，再传入现场实参。绑定字段遵循普通移动和借用规则。

| 构造函数 | 返回类型 | 回调约束 | 调用方式 |
|---|---|---|---|
| `std::lambda` | `std::Lambda` | `std::Callable<R, ...>` | 共享借用，可用 `val` 重复调用 |
| `std::lambda_mut` | `std::LambdaMut` | `std::CallableMut<R, ...>` | 独占借用，用 `var` 保存可变状态 |
| `std::lambda_once` | `std::LambdaOnce` | `std::CallableOnce<R, ...>` | 按值传入，可移动绑定的资源 |

`R` 为回调返回类型，无返回值时写 `void`。省略号表示依次列出回调的参数类型，包括绑定的参数。

如果回调按值接收绑定的资源，`lambda` 不能从共享借用中移出该资源。`lambda_mut` 允许移出，但不会为下次调用补回资源。只需消费一次时用 `lambda_once`。

### 泛型匿名函数

```mml standalone
import std;

func main() -> i32 {
    val identity = func<T>(x: T) -> T { return x; };
    val inner = std::lambda(
        (base: i32, x: i32) -> i32 { return base + x; },
        std::tuple!(10)
    );
    val outer = std::lambda(
        func<F: std::Callable<i32, i32>>(f: F, x: i32) -> i32 {
            return f(x) * 2;
        },
        std::tuple!(inner)
    );
    if !identity(true) { return 1; }
    return identity(outer(5)) - 30;
}
```

同一个 `identity` 在两处调用分别推断为 `bool` 和 `i32`。构造三种 Lambda 时只保存回调和前置参数。调用时，`C::Types` 取得捕获 Tuple 的字段类型，`args.types` 取得现场实参类型，`return_of<F, C::Types, args.types>` 按这个顺序推断结果。函数体中对 `f` 的调用由显式 `Callable` 约束保证。

嵌套时，直接把内层对象放进外层的 Tuple。`Lambda<F,C>` 中的 `F` 是绑定前的完整函数类型，`C` 是保存绑定值的 Tuple 类型。`function_get` 要求函数符号，不能把带有捕获值的对象转换为裸函数指针。

```mml standalone
import std;
import std::meta;
func main() -> i32 {
    val inner = std::lambda(
        (base:i32, x:i32) -> i32 {return base+x;},
        std::tuple!(10)
    );
    val outer = std::lambda(
        (f:std::Lambda<func(i32,i32)->i32, std::meta::Tuple<i32>>, x:i32) -> i32 {
            return f(x)*2;
        },
        std::tuple!(inner)
    );
    std::println!("{}",outer(5));
    return 0;
}
```

这里 `inner(5)` 得到 15，外层输出 30。参数 `x` 已经是一个整数，直接传给 `f` 即可。

`CallOnce` 遵循普通的按值传参规则。绑定了资源时，调用会移走资源，再次使用原值会报错。整个对象可复制时，每次调用可以使用一份副本。

```mml standalone
import std;

func main() -> i32 {
    val plus_two = std::lambda(
        (a: i32, b: i32) -> i32 { return a + b; },
        std::tuple!(2)
    );
    return plus_two(40) - 42;
}
```

### Union 变体

`std::meta::variants_of<T>()` 按声明顺序返回 Union 的 `Types` 序列。对于泛型 Union，序列中的元素使用实际类型实参。

`std::meta::options_of<T>()` 按声明顺序返回 Enum 的 `Values` 序列，`Options` 是同一类型的别名。每个 `Value` 含 `.type` 和 `.literal`。在 `static for value in std::meta::options_of<T>()` 的循环体里，`std::meta::replace(value.literal)` 会插入当前枚举值的表达式。

函数实参、数组和聚合初始化列表支持按字段展开。用 `static for field in std::meta::members_of<T>()` 遍历，花括号内写一个表达式，末尾不加分号。`std::meta::replace(field.name)` 在成员访问位置替换为当前字段名，成员访问遵守普通可见性规则。

```mml standalone
import std::meta;
using _ = std::meta::Tuple;

func sum(a: i32, b: i32) -> i32 { return a + b; }

func main() -> i32 {
    val pair = Tuple<i32, i32>{10, 32};
    return sum(static for field in std::meta::members_of<Tuple<i32, i32>>() {
        pair.std::meta::replace(field.name)
    }) - 42;
}
```

这里的两个实参依次是 `pair._0` 和 `pair._1`。当字段列表依赖类型包时，具体字段由实例化后的类型决定。

宏序列只允许通过 `static for` 逐项展开。可以读取 `.count`，使用下标会在展开时报错。

派生只能针对绑定所在模块定义的类型，导入类型的别名也遵循这一规则。可以导入其他模块定义的宏，并将它绑定到本模块的类型。

类型绑定宏统一用 `macro<T>` 声明。以下示例在绑定时读取目标类型的字段，为它生成一个只读接收者的 `dump` 方法。

```text
import std;
import std::fmt;
import std::meta;

macro<T> func dump!($self) {
    const name = std::meta::type_name<T>();

    std::print!("{}:{{", name);

    static for member in std::meta::members_of<T>() {
        std::meta::assert(std::meta::require_check(member.type, std::fmt::Display));

        std::print!("{}:{}",
            std::meta::str(member.name),
            self->std::meta::replace(member.name)
        );
    }

    std::print!("}}");
}
```

### 绑定与可见性

```text
unit Point {
    x: i32;
    y: i32;
}

impl Point {
    pub func dump($self) = dump!<Point>();
}
```

`impl Point` 指定生成方法所属的类型。块内的绑定左侧声明方法名、接收者和可见性。右侧的 `dump!<Point>()` 指定宏及其编译期类型实参。`self` 由左侧的接口签名提供，所以右侧参数列表为空。对于这个示例，类型实参必须与接收者的 owner 一致。接收者必须与宏声明完全一致。例如，`dump!($self)` 要绑定到 `dump($self)`，写成 `dump(self)` 会变成按值接收。`macro<T>` 只能通过绑定展开，绑定完成后使用 `point.dump()` 调用生成的方法。

`pub` 由绑定处决定。上例生成公开方法，省略 `pub` 则按普通接口的默认可见性处理。生成体可以通过自己的 `self` 访问私有字段，包括上例的 `x` 和 `y`。通过其他对象访问字段时，仍执行普通可见性检查。

`macro unit` 声明可复用的方法集合。集合里的调用省略类型实参，应用集合的 Unit 自动提供 `T`。每个方法自行决定是否带 `pub`。

```text
macro unit DumpAble {
    pub func dump($self) = dump!();
}

unit Point: DumpAble {
    x: i32;
    y: i32;
}
```

`Point: DumpAble` 为 `Point` 生成 `dump()`。同一个集合可以应用到多个 Unit。用 `unit A: B && C && D {}` 按顺序应用多个集合。各集合生成的方法名必须互不冲突，且不能与 Unit 已声明的方法冲突。通过 `export macro unit` 可以让导入方应用集合。

也可以只借用方法签名。下例要求 `T` 具备上面 `DumpAble` 的全部公开方法。

```text
generic CanDump(T) = T:DumpAble;

func<T:CanDump> show(value:$T) {
    value->dump();
}
```

这里的 `T:DumpAble` 等价于 `interface T { pub func dump($self); }`。编译器只检查签名，不展开宏，也不会为类型补齐缺失的方法。手写了相同公开方法的类型同样满足约束。私有辅助方法不参与检查，集合至少要有一个公开方法。可以用 `&&` 和 `||` 与其他约束组合，跨模块使用时要导入定义模块并引用其导出的集合。

当前集合应用支持非泛型 Unit。具体的泛型实例继续使用直接绑定，例如 `impl Box<i32> { pub func dump($self) = dump!<Box<i32>>(); }`。

绑定时，宏声明和接口声明中的类型别名分别按各自模块的 `using` 解析。参数、返回值和嵌套泛型实参可以使用不同的别名，只要最终类型相同。引用的可变性和数组长度仍须一致。

```mml standalone
import std;
import std::reflect;
using _ = std::String;

export unit Point { pub x:i32; pub y:i32; }
unit Line { pub start:Point; pub end:Point; }

impl Point {
    pub func dump($self) = std::reflect::dump!<Point>();
    api func format($self) -> String = std::reflect::format!<Point>();
}
impl Line {
    pub func dump($self) = std::reflect::dump!<Line>();
    pub func format($self) -> String = std::reflect::format!<Line>();
}


func main() {
    val line = Line{Point{10, 20}, Point{100, 200}};
    std::println!("{}", line);
}
```

### 展开与类型检查

1. 找到 `Point` 和 `dump!` 的声明，将宏的 `T` 替换为 `Point`。泛型 Unit 要提供具体类型实参，例如 `Box<i32>`。展开从 Unit 声明读取字段列表，随后语义检查在具体实例上解析字段类型。
2. `type_name<T>()` 取得编译期类型名，返回 `const str`。首条 `std::print!` 的 `{{` 输出一个左花括号。
3. `members_of<T>()` 返回声明顺序的编译期字段序列，元素至少携带字段名和字段类型。`static for` 对每个字段展开一次循环体，空 Unit 展开零次。
4. `require_check(member.type, std::fmt::Display)` 返回编译期布尔值。`assert(condition)` 接受编译期 `bool`，条件为假时终止此次宏展开。
5. 对同一个字段值，`str(member.name)` 生成字段名字面量，`replace(member.name)` 在 `self->` 后生成一个字段标识符。例如字段 `x` 分别生成 `"x"` 和 `self->x`。
6. 用绑定左侧的签名注册生成的方法，并按普通接口体执行语义检查。展开和宏体检查失败时，错误指向绑定右侧的宏调用。使用 `macro unit` 时指向应用集合的位置。

例如，只需 `import std::reflect;` 就能为具有 `i32` 字段的 `Point` 绑定 `std::reflect::dump!<Point>()`。如果 `Line` 的字段是 `Point`，还要让 `Point` 满足 `Display`。单独实现 `Point.dump()` 不会提供 `Point.format()`。

本节开头手写的 `dump!` 等价于生成以下接口。字段之间没有分隔符，末尾也没有换行。需要调整输出时，在宏体中显式写入分隔符或改用 `println!`。

```text
impl Point {
    pub func dump($self) {
        const name = "Point";
        std::print!("{}:{{", name);
        std::print!("{}:{}", "x", self->x);
        std::print!("{}:{}", "y", self->y);
        std::print!("}}");
    }
}
```

例如 `Point{1, 2}` 调用 `dump()` 后会输出 `Point:{x:1y:2}`。反射查询和约束检查在编译期完成，打印在调用生成方法时执行。标准库的 `std::reflect::dump!` 会额外插入空格，显示为 `Point:{ x:1 y:2 }`。枚举派生和容器引用遍历见[反射展示](reflect.md)。

## Driver 与反射

Driver 在编译期间运行，用 `inject` 把返回的源码追加到当前文件。下面的项目从枚举读取第一个成员的属性，生成一个函数。运行 `mlc run app` 即可验证。

编辑器不会执行 Driver。首次打开带 `inject` 的文件，或注入结果过期时，编辑器会在调用处提示运行 `mlc build`。构建后，生成的声明可以参与类型检查和悬停提示，跳转到定义会定位到 `inject`。

`Project.toml` 用 `Requires` 声明依赖。示例中的两个目标位于同一项目，也可以用 `mlc install logos` 安装 Driver 给其他项目使用。

```toml
[Project]
Name = "demo"
Version = "1.0.0"
OutputDir = "build"

[[Project.Packages]]
Name = "logos"
Targets = ["logos"]

[[Project.Targets]]
Name = "app"
Type = "bin"
Entry = "app.mml"
Requires = [
    { Name = "std", Version = "Latest", Type = "Source" },
    { Name = "c_std", Version = "Latest", Type = "Source" },
    { Name = "system", Version = "Latest", Type = "Source" },
    { Name = "logos", Version = "1.0.0", Type = "Driver" },
]

[[Project.Targets]]
Name = "logos"
Type = "driver"
Entry = "generator.mml"
Requires = [
    { Name = "std", Version = "Latest", Type = "Source" },
    { Name = "c_std", Version = "Latest", Type = "Source" },
    { Name = "system", Version = "Latest", Type = "Source" },
]
```

`generator.mml` 必须导出唯一的非泛型 Driver 入口。用 `export attribute` 声明自定义属性，属性参数保留括号内的原始文本。

```mml
import std::base;
import std::reflection;
import std::ctfe;

export attribute regex;
export driver func generate(input: std::reflection::Enum)
    -> std::reflection::Code<std::reflection::Module> {
    if (input.variants.at(0)->attributes.at(0)->args.len() != 5) {
        std::ctfe::error!("expected a quoted three-byte pattern");
    }
    return std::reflection::Code<std::reflection::Module>{
        std::base::String::from("func generated()->i32 { return 0; }")
    };
}
```

`app.mml` 显式导入 Driver 和 `std::meta`。调用名由目标名与入口函数名组成。

```mml
import logos;
import std::meta;
enum Token(i32) { #[logos::regex("abc")]# Word(0) }
inject logos::generate#(std::meta::code_of(Token));
func main()->i32 { return generated(); }
```

- `code_of` 只能作为 `inject` 的参数，读取当前文件的原始声明。不能反射宏、具体泛型实例或生成结果。
- 普通参数允许可立即折叠的值，包括标量、`str`、定长数组、枚举和符合要求的 Unit。不能传入指针或调用 const func 求值。
- `Code<Module>` 可返回多条声明。指定单一类型时必须返回一条匹配的声明。禁止生成 import、inject、Driver 入口和属性声明。
- 同一文件的调用互相独立，结果按源码顺序追加。Driver 不能通过可达调用执行 IO、FFI 或函数指针调用。
- `std::ctfe::error!()` 或 `std::ctfe::error!(text)` 终止当前求值并报告错误。成功时使用 `--ctfe-out` 查看打印内容。

## 元编程符号的别名

宏在定义处解析别名。可以使用批量 `using`，也可以通过 `export using` 转导出单个符号。

```mml
import std::meta;
using _ = {std::meta::Args, std::meta::Pack, std::meta::members_of}
export using Arguments = std::meta::Args;
```

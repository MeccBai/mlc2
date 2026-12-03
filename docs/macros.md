# 宏函数

`mlc example macros` 和 `mlc example type-bound-macros` 分别输出普通宏与类型绑定宏的独立程序。两份源码都可以保存为 `.m2` 后运行。

`macro func` 在编译期展开。宏可以遍历异构参数包，展开后的函数体按普通语义规则检查。标准库的 `std::format!`、`std::print!` 和 `std::println!` 使用这套机制。

```text
import std;
import std::fmt;
import std::meta;

macro func show_each!(values: std::meta::Args<std::fmt::Display>) {
    static for value in values {
        std::println!("{}", value);
    }
}

func main() {
    show_each!(42, true, "hello");
    show_each!();
}
```

- 定义模块需显式导入 `std::meta`。只调用已导入的宏时，无需额外导入它。
- 宏名在定义和调用时都带 `!`。宏可以声明固定参数和返回类型，最后一个参数必须是 `std::meta::Args<约束名>`。包内每个实参分别检查该约束。
- `static for value in values` 按实参顺序展开循环体，空包展开零次。宏在编译期展开，生成的代码按普通函数参数规则求值和传递实参。
- 跨模块使用时，在定义上写 `export macro func`，调用方导入模块后用路径调用。也可以用 `using println = std::println;` 建立别名，再写 `println!(...)`。

## 格式化与编译期输出

宏的固定 `str` 参数需要在展开时能解析为字符串字面量。标准库格式宏还会检查占位符数量。具体用法见 [格式化与控制台输出](formatting.md)。

在 CTFE 中，显式导入 `std::ctfe` 后可用 `std::ctfe::print!(text)` 和 `std::ctfe::println!(text)` 输出单个 `str`。成功求值时用 `--ctfe-out` 显示输出，求值失败时会显示已经写出的内容。

## 类型绑定宏

类型绑定宏统一用 `macro<T>` 声明。以下示例在绑定时读取目标类型的字段，为它生成一个只读接收者的 `dump` 方法。

```text
import std;
import std::fmt;
import std::meta;

macro<T> func dump!(self) {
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
};

pub Point::func dump(self) = dump!<Point>();
```

绑定左侧声明生成方法的 owner、方法名、接收者和可见性。右侧的 `dump!<Point>()` 指定宏及其编译期类型实参。`self` 由左侧的接口签名提供，所以右侧参数列表为空。对于这个示例，类型实参必须与接收者的 owner 一致。接收者签名必须与宏兼容。`macro<T>` 只能通过绑定展开，绑定完成后使用 `point.dump()` 调用生成的方法。

`pub` 由绑定处决定。上例生成公开方法，省略 `pub` 则按普通接口的默认可见性处理。生成体可以通过自己的 `self` 访问私有字段，包括上例的 `x` 和 `y`。通过其他对象访问字段时，仍执行普通可见性检查。

`macro unit` 声明可复用的方法集合。集合里的调用省略类型实参，应用集合的 Unit 自动提供 `T`。每个方法自行决定是否带 `pub`。

```text
macro unit DumpAble {
    pub func dump(self) = dump!();
};

unit Point: DumpAble {
    x: i32;
    y: i32;
};
```

`Point: DumpAble` 为 `Point` 生成 `dump()`。同一个集合可以应用到多个 Unit。用 `unit A: B && C && D {}` 按顺序应用多个集合。各集合生成的方法名必须互不冲突，且不能与 Unit 已声明的方法冲突。通过 `export macro unit` 可以让导入方应用集合。

当前集合应用支持非泛型 Unit。具体的泛型实例继续使用直接绑定，例如 `pub Box<i32>::func dump(self) = dump!<Box<i32>>();`。

### 展开与类型检查

1. 找到 `Point` 和 `dump!` 的声明，将宏的 `T` 替换为 `Point`。泛型 Unit 要提供具体类型实参，例如 `Box<i32>`。展开从 Unit 声明读取字段列表，随后语义检查在具体实例上解析字段类型。
2. `type_name<T>()` 取得编译期类型名，返回 `const str`。首条 `std::print!` 的 `{{` 输出一个左花括号。
3. `members_of<T>()` 返回声明顺序的编译期字段序列，元素至少携带字段名和字段类型。`static for` 对每个字段展开一次循环体，空 Unit 展开零次。
4. `require_check(member.type, std::fmt::Display)` 返回编译期布尔值。`assert(condition)` 接受编译期 `bool`，条件为假时终止此次宏展开。
5. 对同一个字段值，`str(member.name)` 生成字段名字面量，`replace(member.name)` 在 `self->` 后生成一个字段标识符。例如字段 `x` 分别生成 `"x"` 和 `self->x`。
6. 用绑定左侧的签名注册生成的方法，并按普通接口体执行语义检查。绑定展开错误报告绑定位置，字段约束失败同时给出宏中断言的位置。

上例等价于生成以下接口。字段之间没有分隔符，末尾也没有换行。需要调整输出时，在宏体中显式写入分隔符或改用 `println!`。

```text
pub Point::func dump(self) {
    const name = "Point";
    std::print!("{}:{{", name);
    std::print!("{}:{}", "x", self->x);
    std::print!("{}:{}", "y", self->y);
    std::print!("}}");
}
```

例如 `Point{1, 2}` 调用 `dump()` 后会输出 `Point:{x:1y:2}`。反射查询和约束检查在编译期完成，打印在调用生成方法时执行。

## Driver 与反射草案

`driver func` 和反射 API 仍处于设计阶段。计划由编译器提取 Enum、Unit、Union、Generic 和函数签名等只读元数据，通过固定布局的结构传给 CTFE worker。driver 返回 `Code`，编译器将其作为 token 序列重新解析，再检查生成的声明。

计划中的 `std::meta::code_of(function)` 会读取已有函数定义的 token，包括签名和函数体，使 driver 能包装或改写已有实现。签名查询使用结构化反射接口。绑定语法、同名替换和 builder 集成尚待确定。

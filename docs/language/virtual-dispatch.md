# 显式动态分发

当调用方只关心一组方法时，可以用 `std::meta::VPtr<G>` 接收不同类型的借用。虚表方法只允许 `$self` 和 `$mut self`，不能通过虚指针按值取走对象。每个模块可以为自己的类型单独建表。调用方只需要知道约束 `G`。

```mml standalone
import std::meta;

generic Able(U, T) = interface U {
    func get($self) -> T;
    func set($mut self, n: T);
};
unit A { pub x: i32; };
impl A {
    pub func get($self) -> i32 { return self->x; }
    pub func set($mut self, n: i32) { self->x = n; }
}

global const Ables = std::meta::VTable(Able<i32>, A);

func read(p: std::meta::VPtr<Able<i32>>) -> i32 {
    return p->get();
}

func main() -> i32 {
    var a = A{5};
    val p = std::meta::VMutPtr(Ables, @mut a);
    p->set(42);
    return read(p) - 42;
}
```

## 建表和借用

- 用 `global const` 声明模块内的表。跨模块使用时，必须把 `export` 放在最前面，例如 `export global const Ables = std::meta::VTable(Able<i32>, A);`。约束的类型参数必须给全。后面逐个列出具体类型，同一张表中不能重复。
- 建表时检查每个类型的全部约束，包括关联函数和运算符。只有带接收者的方法可以通过 `->` 调用。含 `no_send` 资源的类型不能入表。
- 用 `std::meta::VPtr(Ables, @a)` 只读借用，用 `std::meta::VMutPtr(Ables, @mut a)` 独占借用。借用期间仍遵守普通借用规则。
- 来自不同表的指针可以传给同一个函数，前提是约束声明和类型实参完全相同。只读借用不能恢复可写权限，也不能从动态指针取回具体类型。

## 转移资源

沿用上面的 `Able` 和 `A`，在文件顶部增加 `import std::mem;`，用下列声明替换原来的 `main`。

```mml
global const Owners = std::meta::ResVTable(Mem, Able<i32>, A);

#[unsafe]# func main() -> i32 {
    val a: res = std::mem::alloc<A>(1);
    $a = A{5};
    val p: res = std::meta::ResVPtr(Owners, a);
    p->set(42);
    return read(p) - 42;
}
```

`ResVTable` 的第一个参数必须写明释放策略。默认内存策略也要写出 `Mem`。自定义策略可以用只读引用 `$T` 或可写引用 `$mut T` 作为句柄。

`ResVPtr` 消耗已有资源，保留原来的释放策略。上例中 `p` 的类型是 `res<Mem, std::meta::VMutPtr<Able<i32>>>`。调用 `read(p)` 只借用资源。借用存活期间不能移动所有者，所有者离开作用域时按原策略释放。

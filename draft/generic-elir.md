# 泛型 ELIR 与能力求解

当前实现已接入新的 Generic 声明和能力求解器，标准库已迁移。普通泛型函数和方法统一绑定到 [GSIR](../crates/gsir/src/lib.rs)。[解释器适配器](../crates/semantic/src/ast/gsir/body.rs) 处理参数、局部槽位、作用域、分支、循环和返回。[定义期检查器](../crates/gsir/src/verify.rs)通过[语义层适配器](../crates/semantic/src/ast/gsir/verify.rs) 和实例化器共用同一份 GSIR。前者在模块全局声明可用后检查表达式、调用、for 和 match，按字段记录移动，在控制流合流点和循环回边检查重复消费。后者仍负责具体 ELIR、安全检查和析构。宏继续按 Syntax IR 展开。

当前实现仍允许类型依赖的操作留到实例化。尚未形成完整的符号化 ELIR。对类型包展开、宏生成的表达式以及尚未求出的复杂返回类型，定义期检查器不猜测具体签名。

## 要解决的问题

[能力求解器](../crates/gsir/src/solver.rs) 在声明时计算各分支保证的方法和可能的方法，实例化时由 GSIR 的[具体求值器](../crates/gsir/src/evaluate.rs)对实际类型验证原始表达式。反向推断只使用保证成立的接口签名。能力声明中的名字在定义模块解析，方法可见性按使用该约束的模板所在模块检查。目标是让定义阶段完成可复用的语义分析，即使模板从未实例化，也能发现未定义名称和缺失的能力要求。

最难的地方是区分两种依赖。调用某个方法需要先证明方法存在，调用哪个实现可以等到实例化。反射宏甚至要等到知道具体类型，才能确定会产生哪些调用。希望找到一套规则同时覆盖普通泛型、类型包、宏反射和模板特化。

## 已确认的设计方向

### 能力求解

- 函数体依赖的能力必须显式声明。编译器发现缺失要求时给出诊断，不自动补充约束。unsafe 也不能绕过能力检查。
- Generic 按结构匹配。一个约束提供另一个约束的全部要求即可满足后者。拒绝冲突要求。允许关联类型等价传递、组合类型属性推导和递归约束，递归求解使用 Active。
- 未知类型不得直接访问字段。已知模板可以访问声明的字段，继续遵循可见性。未知长度的 Tuple 不允许直接访问固定下标，使用 static for。
- 数值字面量沿用默认 i32 和数值类型要求，允许混合数值提升。Add、比较等已有固定签名要求的运算符沿用现有规则，保留 env 参数，不新增自定义签名。
- 已知 Union 和 Enum 模板可以做完备性检查。Union 定义不能有重复候选。不同类型参数具体化为同一类型时仍需保证候选唯一。

### 调用与 Source Summary

所有 Generic 的类型参数都允许携带来源标记。约束名前的标记表示接收者 Self。每个约束有独立的槽位空间，按现有规则允许契约退化，禁止提升。来源不改变类型身份和 ABI。类型包逐项保留标记，具体化后清除不携带引用的类型上的标记。

```mml
Callable<void, i32>
Callable<'$i32, '$i32, $i32>
F:'Callable<'$i32>
```

第二个例子中，返回引用关联第一个输入。第三个例子中，返回引用关联回调对象自身。没有 Self 的普通函数指针不能满足显式要求 Self 来源的约束。

Callable、CallableMut、CallableOnce 均要求完整签名，首项为返回类型，void 显式填写，其余为输入类型包。允许由调用签名反推类型，也允许拼接捕获参数和外部参数。只接受唯一解。通过通用约束表达这些能力，不给标准库类型增加专属规则。

### 所有权和安全检查

未知 T 可能拥有资源或携带引用。沿用 Place 和控制流分析，同一路径重复消费同一位置要求 Copy，包括循环中的重复消费。互斥分支各消费一次不要求 Copy。按字段追踪部分移动。

```mml
func<T> choose(value:T, flag:bool) -> T {
    if flag {
        return value;
    }
    return value;
}
```

Copy 不解除借用限制。跨线程转移必须证明 Send。定义阶段执行抽象检查，实例化后保留完整安全检查。析构在 ELIR 实例化时根据实际类型和移动状态处理。

### 执行阶段

普通泛型与泛型 const func 共用 Generic ELIR。依赖类型的布局、大小等计算推迟到具体化。CTFE 沿用宿主执行和定义处解析规则。宏继续解释执行，能立即展开的部分先展开，依赖具体类型的部分延迟。

## 正向能力表达式

Generic 以函数形式接收被约束的类型，整个函数体只描述一个能力表达式。定义阶段在抽象类型上分析表达式，生成可供泛型函数体使用的不透明类型及其能力摘要。实例化时用具体类型验证原表达式并绑定实现。这里的描述对象只存在于编译期。

```mml
generic Reader(T) {
    return interface T {
        func read($self) -> i32;
    };
}

generic ReaderWriter(T) {
    return Reader(T) && interface T {
        func write($mut self, value:i32);
    };
}

generic Printable(T) {
    return all(std::meta::members_of<T>(), Display);
}
```

- `interface` 是表达式，声明结构、方法签名和关联类型要求，可以直接参与组合。
- `&&` 要求两侧同时成立，`||` 要求至少一侧成立。允许调用其他 Generic。**禁止逻辑否定 `!` 和负向能力要求。** 此限制只作用于能力表达式。
- `all` 对一组元素逐项要求同一能力，无须在 Generic 中编写静态循环。宏仍然可以用 static for 生成逐项代码。
- 基础属性通过 `std::meta` 的正向谓词表达，例如 `move_able(T)`、`is_union(T)`、`is_ref(T)`、`is_res(T)`。Copy 和 Move 独立判断，不能用一个的否定定义另一个。详见[基础谓词](#基础谓词)。
- 不把任意布尔计算、运行期分支或任意 CTFE 程序自动纳入约束求解。

### 能力摘要

```mml
generic Access(T) {
    return Copy(T) && (Reader(T) || Writer(T));
}
```

此处假设 Reader 和 Writer 没有共同方法。函数体可以直接复制 T，但不能无条件调用 read 或 write。若两个分支均提供兼容的同一方法，则应当能使用该共同能力，即使两个 Generic 名称不同。

| 摘要 | 用途 |
|---|---|
| 保证能力 Must | 每条可行路径都成立，供函数体直接使用 |
| 可能能力 May | 至少一条路径提供，不能直接授权调用 |
| 原始表达式 | 保留分支关系、投影依赖和量化要求，供具体实例验证 |

只存两组集合会丢失信息。例如 `(A(T) && B(T)) || C(T)` 和 `A(T) || (B(T) && C(T))` 可能具有相同的两组摘要，但仅满足 C 的类型只能通过前者。保留表达式树，避免把多个独立的或条件全部展开成分支组合。对正向约束增加实现通常不会使已有证明失效，但改变类型成员集合、签名或关联类型仍可能影响结果。

## 表达式规则与迁移决定

### 声明和求解

以下两种写法等价。约束位置仍可写 `T:A`，首个实参由被约束的类型提供。

```mml
generic A(T) = Copy(T) && Send(T);

generic A(T) {
    return Copy(T) && Send(T);
}
```

- 从左到右建立证明。先通过 `interface T { using Item; }` 声明关联类型，再使用 `T::Item`。或分支不能借用另一支独有的证明。
- 用 `T::Item == U` 表达类型相等。只做结构化求解，不要求证明任意逻辑等价。Active 用于检测递归，不能单凭命中就证明成立。
- 或分支中的同名方法可以具有不同的返回类型。若无法给出统一的可用签名，该方法不进入共同能力。多个候选导致同一推断变量出现不同解时拒绝歧义。
- 可以在 interface 上声明带约束的类型参数，表达对方法结果的共同要求。

```mml
generic NumericGetter(T) = interface<R:Numeric> T {
    func get($self) -> R;
};
```

此例由实现推断 R 并验证 Numeric，不能由此假定结果一定是 i32。若只需约束单个位置，考虑直接写约束，省略局部参数名。局部 R 的绑定细节见文末。

### 基础谓词

以下谓词位于 std::meta。

| 类别 | 谓词 |
|---|---|
| 值的能力 | copy_able(T)、move_able(T)、send_able(T) |
| 类型形状与资源属性 | is_ref(T)、is_res(T)、is_unit(T)、is_union(T)、is_enum(T)、is_array(T) |
| 数值属性 | is_integer(T)、is_float(T)、is_signed(T)、min_bits(T, N)、max_bits(T, N) |

类型形状与资源属性是两个维度。资源引用同时满足 is_ref 和 is_res，普通引用满足 is_ref。move_able 只判断类型的移动能力，某个位置当前能否移动由安全检查判断。

判断类型形状时，`is_ref`、`is_union` 等谓词忽略 `val`、`const` 限定符。此规则仅用于形状判断，保留原类型的身份和读写限制。`is_ref(T)` 成立后允许提取引用指向的类型。`is_res(T)` 递归检查聚合成员，因此含资源字段的 Unit 可以同时满足 `is_unit` 和 `is_res`。

### 全称约束与宏

```mml
all(std::meta::members_of<T>(), Display)
all(Args, Copy)
all(Args, Convertible<i32>)
```

支持带额外参数的 Generic。对成员记录逐项检查其类型。空集合通过。Unit 和 Tuple 枚举直接成员，私有成员参与验证但不因此开放访问。Union 枚举候选类型。基础类型不能用作成员枚举的输入。嵌套 Unit 不自动递归。

静态检查成功的分支可以使用新证明的能力，退出分支后撤销。在 static for 中遍历已由 all 验证的同一集合时，逐项继承对应证明。参见现有[反射宏](../packages/std/0.5.3/source/std/reflect.mml)。

### 调用、特化与迁移

```mml
generic Callable(F, R, Args:std::meta::Types) {
    return interface F {
        #[operator(Call)]#
        func call($self, args:Args) -> R;
    };
}
```

Call 系列通过 interface 和运算符签名表达。`env` 按普通输入参数计入 `Args`。普通函数指针仍适用前文的 Self 来源限制。

所有转发调用都复用现有 Source Summary。将被调用函数的返回槽位映射到实际传入的实参来源，再按现有规则合并。编译器不识别 Lambda 的类型名、字段名或捕获参数的位置。

以 [std::Lambda](../packages/std/0.5.3/source/std/utils.mml) 为例，`call` 把存于自身的捕获值和外部参数转发给内部函数。假设内部函数的第一个实参取自捕获字段，第二个实参来自外部参数 `b`。

| 内部函数的来源契约 | 对外等效的来源契约 |
|---|---|
| `func select(a:'$i32, b:$i32) -> '$i32` | `func call('$self, b:$i32) -> '$i32` |
| `func select(a:$i32, b:'$i32) -> '$i32` | `func call($self, b:'$i32) -> '$i32` |

若内部返回值同时关联两个实参，对外保留 Self 和 b 两个来源。若均不关联，转发本身不新增来源。

禁止通过未确定的模板参数间接选择特化。例如在 S 未知时不能依赖 Sorter<S> 的特化能力。必须显式确定并检查对应特化，不能遍历已有特化猜测共同能力，也不能把未证明的操作留到实例化时放行。

实施时统一移除旧式 generic_assert、generic_operator 和 generic_is_* 等要求，迁移标准库、示例、文档、LSP 和测试，旧 .mg 缓存失效。此草案本身不改变现有语法。

## 仍需确认的细节

1. **局部类型的绑定与作用域**。建议从 T 的实现反推唯一的 R，并检查 Numeric。要求实现能够返回调用方任选的 R 是另一种语义。建议 R 仅在该 interface 中可命名，外部要命名结果时使用外层参数或关联类型。
2. **局部类型的一致性**。建议同一 interface 内重复出现的 R 必须相同，不同 interface 的局部参数互相独立。重复调用同一实现的 get 返回同一抽象类型。不同或分支不自动合成一个新的局部类型约束。

## 实现备忘

可考虑在语义绑定完成后、最终线性化前保存参数化函数体。现有 LinearBody 已经包含临时值编号、指令区间和跳转位置。一次抽象转移可能生成不同数量的指令，具体化时需要保持求值顺序。可复用现有线性化器、Active 抢占和实例发布流程，让 LLVM 后端继续只接收具体 ELIR。

还需确定 .mg 的模板表示、跨包符号重绑定、缓存失效、诊断位置和警告去重。性能收益尚未实测，应分别衡量未使用模板的前置检查成本和重复实例化节省的时间。

相关入口包括 [实例函数体](../crates/semantic/src/ast/function/instantiate/body.rs)、[ELIR](../crates/semantic/src/ast/linear.rs)、[约束匹配](../crates/semantic/src/ast/constraints.rs) 和 [模板存储](../crates/builder/src/artifacts/templates.rs)。

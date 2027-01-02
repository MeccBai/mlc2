mod support;
use std::{fs, process::Command};
fn check(source: &str, error: Option<&str>) {
    let root = tempfile::tempdir().unwrap();
    support::write_modules(root.path(), source);
    fs::write(root.path().join("config.toml"), "").unwrap();
    let out = support::run_with_library(
        Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root.path())
            .args(["build", "main.mml", "--config", "config.toml"]),
    );
    let log = String::from_utf8_lossy(&out.stderr);
    if let Some(msg) = error {
        assert!(
            !out.status.success() && log.contains(msg) && !log.contains("internal compiler error"),
            "{source}\n{log}"
        );
        return;
    }
    assert!(out.status.success(), "{source}\n{log}");
    let status = Command::new(
        root.path()
            .join("build/default/main")
            .with_extension(std::env::consts::EXE_EXTENSION),
    )
    .status()
    .unwrap();
    assert!(status.success(), "{status}");
}
#[test]
fn associated_items() {
    check(
        r#"
import std::meta;
using _ = std::meta::Tuple;
generic Readable(T) = interface T { using Item; func read($self)->T::Item; }
export unit<T> Cell { pub using Item=T; pub value:Item; }
impl Cell<T> {
    api func read($self)->T {return self->value;}
}
func<I:Readable> read(c:I)->I::Item {return c.read();}
generic Readers(P:std::meta::Types) = all(P, Readable);
unit<I:Readers> Batch {pub using Row=Tuple<I::Item>;pub row:Row;}
func<I:Readers> project(row:Tuple<I::Item>)->Tuple<I::Item>{return row;}
func main()->i32 {
    val x:Cell<i32>::Item=read(Cell<i32>{42});
    val pair=project<Cell<i32>,Cell<bool>>(Tuple<i32,bool>{x,true});
    val row:Batch<Cell<i32>,Cell<bool>>::Row=pair;
    if row._1 {return row._0-42;}
    return 1;
}
"#,
        None,
    );
}

#[test]
fn associated_item_cross_module() {
    check(
        r#"
export unit Source {pub using Item=i32; using Local=bool;}
export unit<T> Holder {pub using Item=T;}
export generic Reader(T) = interface T {using Item;func read($self)->T::Item;}
impl Source {
    api func read($self)->i32{return 42;}
}
// main.mml
import provider;
func<I:provider::Reader> read(x:I)->I::Item{return x.read();}
func main()->i32{
    val a:provider::Source::Item=read(provider::Source{});
    val b:provider::Holder<i32>::Item=a;
    return b-42;
}
"#,
        None,
    );
    check(
        r#"
export unit Source {using Local=bool;}
// main.mml
import provider;
func main()->i32{val x:provider::Source::Local=true;return 0;}
"#,
        Some("private associated type"),
    );
}

#[test]
fn associated_item_signature_mismatch() {
    check(
        r#"
generic Reader(T) = interface T {using Item;func read($self)->T::Item;}
export unit Source {pub using Item=i32;}
impl Source {
    api func read($self)->bool{return true;}
}
func<I:Reader> use_item(i:I){}
func main()->i32{use_item(Source{});return 0;}
"#,
        Some("expected `i32`, found `bool`"),
    );
}

#[test]
fn asserted_associated_types_and_generic_arguments() {
    check(
        r#"
import std;
import std::meta;
generic Reader(T) = interface T {using Item; func read($self)->T::Item;} && Integer(T::Item);
generic Integer(T) = std::meta::is_integer(T);
generic Same(S, T) = interface S { using Item; } && interface T { using Item; } && S::Item == T::Item;
export unit Cell { pub using Item=i32; pub value:i32; }
impl Cell {
    api func read($self)->i32 {return self->value;}
}
func<I:Reader> read(c:I)->I::Item {return c.read();}
func<T,I:Same<T>> same(a:T,b:I){}
func<T:std::Copy> copy_check(a:T){}
func<T:std::Send> send_check(a:T){}
func main()->i32 {
    var n=42;
    copy_check(@mut n);
    send_check(n);
    same(Cell{1},Cell{2});
    return read(Cell{42})-42;
}"#,
        None,
    );
}

#[test]
fn assertion_failures_are_reported_at_instantiation() {
    for (alias, expected, message) in [
        (
            "using Item=i32;",
            "T::Item == i32",
            "public associated type",
        ),
        ("pub using Item=i32;", "T::Item == i64", " == "),
        ("pub using Item=$mut i32;", "T::Item == $i32", " == "),
        ("pub using Item=mut str;", "T::Item == str", " == "),
        ("pub using Item=f32;", "Integer(T::Item)", "is_integer"),
    ] {
        check(
            &format!(
                "import std::meta; generic Integer(T) = std::meta::is_integer(T); generic Bound(T) = interface T {{using Item;}} && {expected}; unit Cell {{{alias}}} func<T:Bound> accept(a:T){{}} func main()->i32{{accept(Cell{{}});return 0;}}"
            ),
            Some(message),
        );
    }
}

#[test]
fn macro_constraint_probes_do_not_publish_failed_assertions() {
    check(
        r#"
import std::meta;
generic Integer(T) = std::meta::is_integer(T);
generic Good(T) = interface T { using Item; } && Integer(T::Item);
unit A {pub using Item=i32;}
unit B {pub using Item=f32;}
unit C {using Item=i32;}
macro func count!(args:std::meta::Args)->i32 {
    var n=0;
    static for arg in args {
        static if std::meta::require_check(arg,Good) {n+=1;}
    }
    return n;
}
func main()->i32 {return count!(A{},B{},C{})-1;}
"#,
        None,
    );
}

#[test]
fn copy_and_send_check_resource_policies() {
    for (constraint, message) in [("Copy", "copy_able"), ("Send", "send_able")] {
        check(
            &format!(
                r#"import std;
resource Local:i32 {{null=-1; no_send=true; deconstruct=close(self);}}
func close(handle:i32){{}}
unit Box {{pub handle:res<Local>;}}
func<T:std::{constraint}> accept(a:T){{}}
func main()->i32{{val h:res<Local> = 7; accept(Box{{h}});return 0;}}"#
            ),
            Some(message),
        );
    }
}

#[test]
fn assertions_project_nested_types_and_apply_parameterized_bounds() {
    check(
        r#"
export generic Has(S, T) = interface S {using Item;} && S::Item == T;
export generic Outer(T) = interface T { using Inner; } && Has(T::Inner, i32) && T::Inner::Item == i32;
export unit Leaf { pub using Item=i32; }
export unit Root { pub using Inner=Leaf; }
// main.mml
import provider;
func<T:provider::Outer> accept(a:T){}
func main()->i32 {accept(provider::Root{});return 0;}
"#,
        None,
    );
}

#[test]
fn resource_constraints_distinguish_borrows_and_ownership() {
    for (constraint, ty, message) in [
        ("send_able", "res<Shared>", None),
        ("copy_able", "$mut Box", None),
        ("send_able", "$Box", Some("send_able")),
        ("send_able", "Wrapped", Some("send_able")),
        ("copy_able", "[Box:2]", Some("copy_able")),
    ] {
        check(
            &format!(
                r#"
import std::meta;
resource Shared:i32 {{null=-1;deconstruct=close(self);}}
resource Local:i32 {{null=-1;no_send=true;deconstruct=close(self);}}
func close(handle:i32){{}}
unit Box {{pub handle:res<Local>;}}
union Wrapped = Box | i32;
generic Bound(T) = std::meta::{constraint}(T);
func<T:Bound> verify(){{}}
func main()->i32{{verify<{ty}>();return 0;}}"#
            ),
            message,
        );
    }
}

#[test]
fn associated_item_visibility() {
    check(
        r#"
generic HasItem(T) = interface T { using Item; }
unit Hidden {using Item=i32;}
func<I:HasItem> use_item(i:I){}
func main()->i32{use_item(Hidden{});return 0;}
"#,
        Some("public associated type"),
    );
}

#[test]
fn propagation_moves_payloads_across_distinct_containers() {
    check(
        r#"
import std;
union Input = i32 ? str;
union Output = bool ? str;
enum Status(i32) = Ready(7) ? Failed(9);
func convert(x:Input)->Output {
    val n = x?;
    return Output{n == 42};
}
func status(s:Status)->Status {
    val v = s?;
    if v.value()!=7 {return Status::Failed;}
    return Status::Ready;
}
func lookup(x:'std::Option<$i32>)->'std::Option<$i32> {
    val p = x?;
    return std::Option{p};
}
func change(x:std::Result<i32,i32>)->std::Result<bool,i32> {
    return std::Result{x? == 42};
}
func main()->i32 {
    val good = convert(Input{42});
    match b = good {
        bool => {if !b {return 1;}},
        _ => {return 2;}
    }
    val bad = convert(Input{"err"});
    match err = bad {
        str => {if str::len(err)!=3 {return 3;}},
        _ => {return 4;}
    }
    if status(Status::Ready).value()!=7 {return 5;}
    if status(Status::Failed).value()!=9 {return 6;}
    val values = std::vec!(42);
    val p = lookup(values.get(0)).unwrap();
    if $p!=42 {return 7;}
    val missing = lookup(values.get(1));
    match stored = missing {
        $i32 => {return $stored;},
        std::None => {}
    }
    if !change(std::Result{42}).unwrap() {return 8;}
    val failed = change(std::Result{std::Failure{17}});
    match e = failed {
        std::Failure => {return e.error - 17;},
        _ => {return 9;}
    }
}
"#,
        None,
    );
}

#[test]
fn propagation_moves_owned_values_and_preserves_short_circuits() {
    check(
        r#"
import std;
func payload(ok:bool)->std::Result<std::String,std::String> {
    if ok {return std::Result{std::String::from("ok")};}
    return std::Result{std::Failure{std::String::from("error")}};
}
func length_of(ok:bool)->std::Result<u64,std::String> {
    val text=payload(ok)?;
    return std::Result{text.len()};
}
func main()->i32 {
    if length_of(true).unwrap()!=2 {return 1;}
    val failed=length_of(false);
    match v = failed {
        std::Failure => {if v.error.len()!=5 {return 2;}},
        _ => {return 3;}
    }
    return 0;
}
"#,
        None,
    );
    check(
        r#"
union Flag = bool ? i32;
func next(n:$mut i32)->Flag {
    $n+=1;
    return Flag{true};
}
func guarded(ready:bool)->Flag {
    var n=0;
    val active=ready && next(@mut n)?;
    return Flag{active == ready && n == if ready {1} else {0}};
}
func main()->i32 {
    val yes=guarded(true);
    val no=guarded(false);
    match a=yes {bool=>{if !a {return 1;}},_=>{return 2;}}
    match b=no {bool=>{if !b {return 3;}},_=>{return 4;}}
    return 0;
}
"#,
        None,
    );
}

#[test]
fn propagation_requires_explicit_declarations_and_exact_failure_types() {
    for (source, error) in [
        (
            "union A = i32 | str; func f(x:A)->A {return A{x?};}",
            "requires a union or enum",
        ),
        (
            "union A=i32?str; union B = i32 | str; func f(x:A)->B {return B{x?};}",
            "propagation union",
        ),
        (
            "union A=bool?i32; union B=bool?i64; func f(x:A)->B {return B{x?};}",
            "must exactly match",
        ),
        (
            "enum A {Ok,Err} func f(x:A)->A {return x?;}",
            "requires a union or enum",
        ),
        (
            "enum A=Ok?Err; enum B=Ok?Err; func f(x:A)->B {val v=x?;return B::Ok;}",
            "same enum",
        ),
        ("enum A(i32)=Ok(1)?Err(1);", "must be distinct"),
        (
            "#[propagate]# enum A {Ok,Err}",
            "propagation marker is internal",
        ),
    ] {
        check(
            &format!("{source} func main()->i32 {{return 0;}}"),
            Some(error),
        );
    }
}

#[test]
fn type_packs() {
    check(
        r#"
import std::meta;
using _ = std::meta::Tuple;
unit<R,T:std::meta::Types> Bind {
    pub callback:func(T)->R;
    pub args:Tuple<T>;
}
unit<A,B> Pair {pub a:A;pub b:B;}
unit<T:std::meta::Types> Wrapper {pub pair:Pair<T>;}
func<R,T:std::meta::Types> invoke(f:func(T)->R,args:Tuple<T>)->R {
    return f(std::meta::Args(args));
}
func<T:std::meta::Types> forward(b:Bind<i32,T>)->i32{
    return invoke<i32,T>(b.callback,b.args);
}
func answer()->i32{return 42;}
func add(x:i32,ok:bool)->i32{if ok {return x+2;}return x;}
func main()->i32{
    val a=Bind<i32,i32,bool>{function_get(add),Tuple{40,true}};
    val w=Wrapper<i32,bool>{Pair{42,true}};
    if forward<i32,bool>(a)!=42 {return 1;}
    if invoke(a.callback,a.args)!=42 {return 2;}
    val b=Bind<i32>{function_get(answer),Tuple{}};
    if forward(b)!=42 {return 3;}
    val inferred=Bind{function_get(add),Tuple{40,true}};
    if forward(inferred)!=42 {return 4;}
    return w.pair.a-42;
}
"#,
        None,
    );
    check(
        r#"
import std::meta;
using _ = {std::meta::Types,std::meta::Tuple}
export unit<T:Types> Saved { pub values:Tuple<T>; }
export func<T:Types> save(values:Tuple<T>)->Saved<T>{return Saved<T>{values};}
// main.mml
import provider;
import std::meta;
func main()->i32{
    val input=std::meta::Tuple{1,2,39};
    val saved=provider::save(input);
    return saved.values._0+saved.values._1+saved.values._2-42;
}
"#,
        None,
    );
    check(
        r#"import std::meta;
unit<T:std::meta::Types> Mixed {pub callback:func(i32,T,bool)->i32;}
func calc(x:i32,y:$i32,z:bool)->i32{if z{return x+$y;}return 0;}
func main()->i32{val m=Mixed<$i32>{function_get(calc)};val a=2;return m.callback(40,@a,true)-42;}"#,
        None,
    );
    check(
        r#"import std::meta;
export const func<T:std::meta::Types> width()->u64{return size<std::meta::Tuple<T>>();}
// main.mml
import provider;
func main()->i32{const n=provider::width<i32,i32>();if n!=8 {return 1;}return 0;}"#,
        None,
    );
    check(
        r#"import std::meta;
macro func count!()->i32 {
    var n=0;
    static for field in std::meta::members_of<std::meta::Tuple<i32,bool>>() { n+=1; }
    return n;
}
func main()->i32{return count!()-2;}"#,
        None,
    );
    check(
        r#"import std::meta;
func<T:std::meta::Types> pick(f:func(T)->i32, x:std::meta::Tuple<T>)->i32{return f(std::meta::Args(x));}
func number(x:i32)->i32{return x;}
func main()->i32{return pick(function_get(number),std::meta::Tuple{true});}"#,
        Some("Conflicting inferred types"),
    );
    check(
        r#"import std::meta;
unit<A,B> Pair {pub a:A;pub b:B;}
unit<T:std::meta::Types> Repeat {pub pair:Pair<T,T>;}
func main()->i32{val t=Repeat<i32>{Pair{21,21}};return t.pair.a+t.pair.b-42;}"#,
        None,
    );
    for bad in [
        "unit<T:std::meta::Types,U> X {}",
        "unit<T:std::meta::Types,U:std::meta::Types> X {}",
        "func<T:std::meta::Types,const N:u64> f() {}",
    ] {
        check(
            &format!("import std::meta; {bad} func main()->i32 {{return 0;}}"),
            Some("final generic parameter"),
        );
    }
    check(
        "import std::meta; unit<T:std::meta::Types> X{pub data:T;} func main()->i32{return 0;}",
        Some("must be expanded"),
    );
    check(
        "import std::meta; unit<A,B> Pair{pub a:A;pub b:B;} unit<T:std::meta::Types> X{pub data:Pair<T>;} func main()->i32{val x=X<i32>{};return 0;}",
        Some("Generic argument count mismatch"),
    );
}

#[test]
fn once_moves_bound_resources() {
    let source = r#"import std;
import std::mem;
func consume(x:res $mut i32)->i32{return $x;}
#[unsafe]#
func main()->i32{
    val owner:res=std::mem::alloc<i32>(1);
    $owner=42;
    val take=std::lambda_once(function_get(consume),owner);
    return take()-42;
}"#;
    check(source, None);
    check(
        &source.replace("return take()", "take();return take()"),
        Some("Use of a moved value"),
    );
}
#[test]
fn anonymous_functions() {
    check(
        r#"import std;
func make()->func(i32)->i32 {return (x:i32)->i32{return x+1;};}
func main()->i32{
    val empty=(){};
    empty();
    val twice=(var n:i32)->i32{n*=2;return n;};
    val nested=(x:i32)->i32{
        val square=(a:i32)->i32{return a*a;};
        return square(x);
    };
    val linear=std::lambda(
        (a:i32,b:i32,x:i32)->i32{return a*x+b;},
        2,3
    );
    if twice(4)!=8 {return 1;}
    if nested(3)!=9 {return 2;}
    if make()(1)!=2 {return 3;}
    if linear(10)!=23 {return 4;}
    if linear(20)!=43 {return 5;}
    return ((x:i32)->i32{return x-42;})(42);
}"#,
        None,
    );
    check(
        "func main()->i32{val outside=42; val f=()->i32{return outside;};return f();}",
        Some("Unknown variable"),
    );
}
#[test]
fn callable_signatures() {
    check(
        r#"
import std::meta;
generic Callable(F, R, A:std::meta::Types) = interface F { #[operator(Call)]# func invoke($self,args:A)->R; }
unit Offset {pub n:i32;}
impl Offset {
    #[operator(Call)]#
    pub func add($self,a:i32,b:bool)->i32{if b{return self->n+a;}return 0;}
}
unit Identity {}
impl Identity {
    #[operator(Call)]#
    pub func<T> take($self,x:T)->T{return x;}
}
func<F:Callable<std::meta::return_of<F,std::meta::args_of<F>>,std::meta::args_of<F>>> invoke(f:F,args:std::meta::Args)->std::meta::return_of<F,std::meta::args_of<F>>{return f(args);}
func<F:Callable<std::meta::return_of<F,std::meta::args_of<F>>,std::meta::args_of<F>>> apply(f:F,x:std::meta::Tuple<std::meta::args_of<F>>)->std::meta::return_of<F,std::meta::args_of<F>>{return f(std::meta::Args(x));}
func plus(a:i32,b:bool)->i32{if b{return a+1;}return 0;}
func done(){}
func finish()->std::meta::return_of<func()>{done();}
func main()->i32{
    finish();
    invoke(function_get(done));
    val a:std::meta::return_of<Identity,i32> =42;
    val b:std::meta::Tuple<std::meta::args_of<Identity,i32>> =std::meta::Tuple{a};
    if b._0!=42{return 1;}
    if invoke(Offset{1},41,true)!=42{return 2;}
    if invoke(function_get(plus),41,true)!=42{return 3;}
    return apply<Offset>(Offset{1},std::meta::Tuple{41,true})-42;
}
"#,
        None,
    );
    check(
        r#"import std::meta;
unit Identity {}
impl Identity {
    #[operator(Call)]#
    pub func<T> take($self,x:T)->T{return x;}
}
func main()->i32{val a:std::meta::return_of<Identity> = 42;return a;}
"#,
        Some("unique signature"),
    );
}
#[test]
fn callable_macro() {
    check(
        r#"import std::meta;
unit Identity {}
impl Identity {
    #[operator(Call)]#
    pub func<T> take($self,x:T)->T{return x;}
}
macro func inspect!()->i32{
    var n=0;
    static for t in std::meta::args_of<func(i32,bool)->i32>(){n+=1;}
    static for t in std::meta::args_of<Identity,i32>(){n+=1;}
    static if std::meta::is_base(std::meta::return_of<Identity,i32>()){n+=1;}
    return n;
}
func main()->i32{return inspect!()-4;}"#,
        None,
    );
}
#[test]
fn nested_callable_bindings() {
    check(
        r#"import std;
import std::meta;
func main()->i32{
    val inner=std::lambda((a:i32,b:i32,c:i32)->i32{return a+b+c;},10);
    val middle=std::lambda(inner,12);
    val outer=std::lambda(middle,20);
    if outer()!=42{return 1;}
    val add=std::lambda((a:i32,b:i32)->i32{return a+b;},10);
    val apply=std::lambda(
        (f:std::Lambda<func(i32,i32)->i32,std::meta::Tuple<i32>>,x:i32)->i32{return f(x);},
        add
    );
    return apply(32)-42;
}"#,
        None,
    );
}

#[test]
fn variadic_call_has_a_return_type_but_no_fixed_parameter_list() {
    let source = r#"import std;
import std::meta;
export unit Answer {}
impl Answer {
    #[operator(Call)]#
    api func answer($self,args:std::meta::Args)->i32{return 42;}
}
"#;
    check(
        &format!(
            "{source}func main()->i32{{val f=std::lambda(Answer{{}},1);return f(true)-42;}}"
        ),
        None,
    );
    check(
        &format!(
            "{source}func main()->i32{{val x:std::meta::Tuple<std::meta::args_of<Answer>> = std::tuple!();return 0;}}"
        ),
        Some("unique signature"),
    );
}

#[test]
fn callable_forward() {
    check(
        r#"import std;
export unit Offset {pub n:i32;}
impl Offset {
    #[operator(Call)]#
    api func add($self,a:i32)->i32{return self->n+a;}
}
func bump(x:$mut i32){$x+=1;}
func add(a:i32,b:i32)->i32{return a+b;}
func main()->i32{
    val x=std::lambda(function_get(add),40);
    val y=std::lambda(function_get(add),21,21);
    val z=std::lambda(Offset{40});
    val inc=std::lambda(function_get(bump));
    var n=1;
    inc(@mut n);
    val read=std::lambda((v:$i32,flag:bool)->i32{if flag{return $v;}return 0;},@n,true);
    if read()!=2{return 2;}
    if z(n)!=42{return 1;}
    return x(n)-y();
}"#,
        None,
    );
}

#[test]
fn callable_receiver_modes() {
    check(
        r#"import std;
export unit Counter {pub n:i32;}
impl Counter {
    #[operator(CallMut)]#
    api func next($mut self,step:i32)->i32{self->n+=step;return self->n;}
}
export unit Finish {pub n:i32;}
impl Finish {
    #[operator(CallOnce)]#
    api func finish(self,x:i32)->i32{return self.n+x;}
}
func main()->i32{
    val add=std::lambda((x:i32,y:i32)->i32{return x+y;},10);
    if add(2)!=12{return 1;}
    var a=std::lambda_mut(add,2);
    if a()!=12{return 2;}
    var c=std::lambda_mut(Counter{5},2);
    if c()!=7{return 3;}
    if c()!=9{return 4;}
    val last=std::lambda_once(c);
    if last()!=11{return 5;}
    val finish=std::lambda_once(Finish{40},2);
    if finish()!=42{return 6;}
    val once=std::lambda_once((n:i32)->i32{return n;},42);
    return once()-42;
}"#,
        None,
    );
}

#[test]
fn anonymous_generic_invocation() {
    check(
        r#"import std;
import std::meta;
func main()->i32 {
    val id = func<T>(x:T)->T {return x;};
    if !id(true) {return 1;}
    if id(42)!=42 {return 2;}
    val inner = std::lambda((base:i32,x:i32)->i32{return base+x;}, 10);
    val outer = std::lambda(
        func<F:std::Callable<i32,i32>>(f:F,x:i32)->i32{return f(x)*2;},
        inner
    );
    val shared = std::lambda(id);
    var exclusive = std::lambda_mut(id);
    val once = std::lambda_once(id, 42);
    if !shared(true) || shared(42)!=42 || exclusive(42)!=42 || once()!=42 {return 3;}
    return outer(5)-30;
}"#,
        None,
    );
}

#[test]
fn return_of_infers_from_argument_structure() {
    check(
        r#"import std::meta;
unit<T> Box {pub value:T;}
unit Unbox {}
impl Unbox {
    #[operator(Call)]#
    pub func<T> get($self,b:Box<T>)->T{return b.value;}
}
func main()->i32{
    val a:std::meta::return_of<Unbox,Box<i32>> = 42;
    return a-42;
}"#,
        None,
    );
}

#[test]
fn ownership_waits_for_concrete_types() {
    let source = r#"func<T> duplicate(x:T){val a=x; val b=x;}
resource Token:i32 {null=-1;deconstruct=close(self);}
func close(n:i32){}
func main()->i32{val t:res<Token> = 7;duplicate(42);return 0;}"#;
    check(source, None);
    check(
        &source.replace("duplicate(42)", "duplicate(t)"),
        Some("moved"),
    );
}

#[test]
fn lambda_checks_arguments_when_called() {
    let source = r#"import std;
func main()->i32 {
    val f=std::lambda((n:i32)->i32{return n;},true);
    return 0;
}"#;
    check(source, None);
    check(
        &source.replace("return 0;", "return f();"),
        Some("Callable argument 1 type mismatch: expected i32, found bool"),
    );
}

#[test]
fn return_projection_rejects_wrong_input_and_respects_inference_order() {
    check(
        r#"import std::meta;
unit Second {}
impl Second {
    #[operator(Call)]#
    pub func<A,B> pick($self,b:B,a:A)->A{return a;}
}
func main()->i32{
    val n:std::meta::return_of<Second,bool,i32> = 42;
    return n-42;
}"#,
        None,
    );
    check(
        r#"import std::meta;
func main()->i32 {
    val x:std::meta::return_of<func(i32)->i32,bool> = 1;
    return x;
}"#,
        Some("Callable argument 1 type mismatch: expected i32, found bool"),
    );
}

#[test]
fn macro_return_projection_uses_input_patterns() {
    check(
        r#"import std::meta;
unit<T> Box {pub value:T;}
unit Unbox {}
impl Unbox {
    #[operator(Call)]#
    pub func<T> get($self,b:Box<T>)->T{return b.value;}
}
macro func probe!()->i32{
    static if std::meta::is_base(std::meta::return_of<Unbox,Box<i32>>()){return 0;}
    return 1;
}
func main()->i32{return probe!();}"#,
        None,
    );
}

#[test]
fn callable_diagnostics_distinguish_arity_and_parameter_position() {
    let source =
        "import std::meta; func main(){val n:std::meta::return_of<func(i32,bool)->i32,i32> = 0;}";
    check(
        source,
        Some("Callable argument count mismatch: expected 2, found 1"),
    );
    check(
        &source.replace("i32> =", "i32,i32> ="),
        Some("Callable argument 2 type mismatch: expected bool, found i32"),
    );
}

#[test]
fn pipeline_reports_the_callback_parameter_and_supplied_item() {
    let source = r#"import std;
import std::pipe;
using _ = {std::pipe::map, std::pipe::filter}
func main() {
    val twice = (n:u32)->u64 { return n*2; };
    val large = (n:$u32)->bool { return $n>10; };
    val list = std::vec!(1,2,3);
    val result = list.iter_val() | map(twice) | filter(large) | std::Vec::from_iter;
}"#;
    check(
        source,
        Some("Callable argument 1 type mismatch: expected u32, found i32"),
    );
    let typed = source.replace("vec!", "vec!<u32>");
    check(
        &typed,
        Some("Callable argument 1 type mismatch: expected $u32, found $u64"),
    );
    check(&typed.replace("$u32", "$u64"), None);
}

#[test]
fn lambda_keeps_captured_reference_live() {
    check(
        r#"import std;
func main()->i32 {
    var n=1;
    val read=std::lambda((v:$i32)->i32{return $v;},@n);
    n=2;
    return read();
}"#,
        Some("live borrow"),
    );
}

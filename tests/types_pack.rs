mod support;

#[test]
fn conditional_return() {
    let gate = r#"
import std::meta;
unit Gate { pub ok:bool; pub n:i32; }
pub Gate::func branch(self)->std::meta::Tuple<bool,i32>{
    return std::meta::Tuple<bool,i32>{self.ok,self.n};
}
"#;
    check(
        &format!(
            "{gate}{}",
            r#"
func read(ok:bool)->i32 {
    val g = Gate{ok,40};
    return g? + 2;
}
func main()->i32 {
    if read(true)!=42 {return 1;}
    if read(false)!=40 {return 2;}
    return 0;
}
"#
        ),
        None,
    );
    check(
        &format!("{gate}func main()->i64 {{return Gate{{true,1}}?;}}"),
        Some("to match the return type"),
    );
    check(
        "func main()->i32 {return 1?;}",
        Some("requires an accessible branch"),
    );
    check(
        &(gate
            .replace("branch(self)", "branch($self)")
            .replace("self.", "self->")
            + "func main()->i32 {return Gate{true,1}?;}"),
        Some("requires an accessible branch"),
    );
    check(
        r#"
import std;
import std::meta;
unit Gate {pub n:i32;}
pub Gate::func branch(self)->std::meta::Tuple<bool,Gate>{
    return std::meta::Tuple<bool,Gate>{self.n>0,Gate{self.n-1}};
}
func<B:std::Try<Gate>> twice(b:B)->Gate {return b??;}
func main()->i32 {
    if twice(Gate{2}).n!=0 {return 1;}
    if twice(Gate{0}).n!=-1 {return 2;}
    return 0;
}
"#,
        None,
    );
}
use std::{fs, process::Command};
fn check(source: &str, error: Option<&str>) {
    let root = tempfile::tempdir().unwrap();
    support::write_modules(root.path(), source);
    fs::write(root.path().join("config.toml"), "").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .env("MLC", support::library())
        .args(["build", "main.mml", "--config", "config.toml"])
        .output()
        .unwrap();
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
using _ = {std::meta::Types,std::meta::Tuple};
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
    val take=std::lambda_once(function_get(consume),std::tuple!(owner));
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
        std::tuple!(2,3)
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
generic Callable {generic_operator<Call>;}
unit Offset {pub n:i32;}
#[operator(Call)]#
pub Offset::func add($self,a:i32,b:bool)->i32{if b{return self->n+a;}return 0;}
unit Identity {}
#[operator(Call)]#
pub Identity::func<T> take($self,x:T)->T{return x;}
func<F:Callable> invoke(f:F,args:std::meta::Args)->std::meta::return_of<F>{return f(args);}
func<F:Callable> apply(f:F,x:std::meta::Tuple<std::meta::args_of<F>>)->std::meta::return_of<F>{return f(std::meta::Args(x));}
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
#[operator(Call)]#
pub Identity::func<T> take($self,x:T)->T{return x;}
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
#[operator(Call)]#
pub Identity::func<T> take($self,x:T)->T{return x;}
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
    val inner=std::lambda((a:i32,b:i32,c:i32)->i32{return a+b+c;},std::tuple!(10));
    val middle=std::lambda(inner,std::tuple!(12));
    val outer=std::lambda(middle,std::tuple!(20));
    if outer()!=42{return 1;}
    val add=std::lambda((a:i32,b:i32)->i32{return a+b;},std::tuple!(10));
    val apply=std::lambda(
        (f:std::Lambda<func(i32,i32)->i32,std::meta::Tuple<i32>>,x:i32)->i32{return f(x);},
        std::tuple!(add)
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
#[operator(Call)]#
api Answer::func answer($self,args:std::meta::Args)->i32{return 42;}
"#;
    check(
        &format!(
            "{source}func main()->i32{{val f=std::lambda(Answer{{}},std::tuple!(1));return f(true)-42;}}"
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
#[operator(Call)]#
api Offset::func add($self,a:i32)->i32{return self->n+a;}
func bump(x:$mut i32){$x+=1;}
func add(a:i32,b:i32)->i32{return a+b;}
func main()->i32{
    val x=std::lambda(function_get(add),std::tuple!(40));
    val y=std::lambda(function_get(add),std::tuple!(21,21));
    val z=std::lambda(Offset{40},std::tuple!());
    val inc=std::lambda(function_get(bump),std::tuple!());
    var n=1;
    inc(@mut n);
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
#[operator(CallMut)]#
api Counter::func next($mut self,step:i32)->i32{self->n+=step;return self->n;}
export unit Finish {pub n:i32;}
#[operator(CallOnce)]#
api Finish::func finish(self,x:i32)->i32{return self.n+x;}
func main()->i32{
    val add=std::lambda((x:i32,y:i32)->i32{return x+y;},std::tuple!(10));
    if add(2)!=12{return 1;}
    var a=std::lambda_mut(add,std::tuple!(2));
    if a()!=12{return 2;}
    var c=std::lambda_mut(Counter{5},std::tuple!(2));
    if c()!=7{return 3;}
    if c()!=9{return 4;}
    val last=std::lambda_once(c,std::tuple!());
    if last()!=11{return 5;}
    val finish=std::lambda_once(Finish{40},std::tuple!(2));
    if finish()!=42{return 6;}
    val once=std::lambda_once((n:i32)->i32{return n;},std::tuple!(42));
    return once()-42;
}"#,
        None,
    );
}

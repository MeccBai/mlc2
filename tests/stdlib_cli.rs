#![cfg(windows)]
mod support;
use std::{
    fs,
    process::{Command, Output},
};
static COMPILER_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
fn compile(source: &str, run: bool) -> (tempfile::TempDir, Output) {
    compile_with_flags(source, run, &[])
}

fn compile_with_flags(source: &str, run: bool, flags: &[&str]) -> (tempfile::TempDir, Output) {
    // Each invocation generates helpers in the same standard-library cache.
    let _guard = COMPILER_LOCK
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let root = tempfile::tempdir().unwrap();
    support::write_modules(root.path(), source);
    fs::write(root.path().join("config.toml"), "").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .args([
            if run { "run" } else { "ll" },
            "main.mml",
            "--config",
            "config.toml",
        ])
        .args(flags)
        .env("MLC", support::library())
        .output()
        .unwrap();
    (root, result)
}
#[test]
fn control_values_evaluate_in_order() {
    let (_, result) = compile(
        r#"
unit Good { pub value:i32; }
unit Bad { pub error:i32; }
union Answer = Good | Bad;
func difference(a:i32,b:i32)->i32 { return a-b; }
func choose(x:i32)->i64 {
    return if x<0 { return 0; } else if x==0 { 1 } else { x };
}
func main()->i32 {
    const label = match "a" { "a"=>1, _=>0 };
    if label!=1 { return 7; }
    const k = if 2>1 { match 2 { 1=>0, 2=>4, _=>1 } } else { 9 };
    var i=1;
    if difference(i, anonymous { i+=1; i }) != -1 { return 1; }
    if false && anonymous { i+=1; true } { return 2; }
    if i!=2 { return 3; }
    while anonymous { i+=1; i<k } { continue; }
    var answer=Answer{Good{i}};
    val n=match p = answer { Good=>p.value, Bad=>{return 4;} };
    return match n {4=>{val a=choose(n);if a==4 {0}else{5}},_=>6};
}
"#,
        true,
    );
    success(&result);
}

#[test]
fn control_values_transfer_ownership_once() {
    let (_, result) = compile(
        r#"
import c_std::io;
resource Token:i32 {null=-1; deconstruct=finish(self);}
#[unsafe]# func finish(n:i32){ c_std::io::putchar(n); }
unit Payload {pub token:res<Token>;}
func make(x:bool)->Payload {
    return if x { var t:res<Token> = 65; Payload{t} } else { var t:res<Token> = 66; Payload{t} };
}
#[unsafe]# func main()->i32 {
    c_std::io::putchar(49);
    anonymous { var owned=make(true); }
    c_std::io::putchar(50);
    return 0;
}
"#,
        true,
    );
    success(&result);
    assert!(
        String::from_utf8_lossy(&result.stdout).contains("1A2"),
        "{:?}",
        result
    );
}

#[test]
fn control_values_reject_invalid_paths() {
    for (source, expected) in [
        (
            "func main()->i32{return if true {1};}",
            "must produce a value",
        ),
        (
            "func main()->i32{return if true {return 1;}else{return 2;};}",
            "No branch produces",
        ),
        (
            "func main()->i32{const x=if true {2}else{false};return x;}",
            "Type mismatch",
        ),
        (
            "func main()->i32{val r=anonymous{var x=2; @x};return $r;}",
            "out of scope",
        ),
    ] {
        let (_, output) = compile(source, false);
        let message = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            !output.status.success() && message.contains(expected),
            "{message}"
        );
    }
}

#[test]
fn inferred_using_reexports_every_path() {
    let (_, output) = compile(
        r#"import std;
export using _ = {std::Vec, std::Option}
export func create() -> Option<Vec<i32>> { return Option { Vec::new() }; }
// main.mml
import provider;
using _ = {provider::Vec, provider::Option}
func make() -> Option<Vec<i32>> { return provider::create(); }
func main() -> i32 {
    var items = make();
    return 0;
}"#,
        true,
    );
    success(&output);
}

#[test]
fn inferred_using_paths_work_with_std() {
    let (_, output) = compile(
        r#"import std;
using _ = std::String;
using _ = {std::Vec, std::Option,}
func make() -> Option<Vec<i32>> { return Option { Vec::new() }; }
func main() -> i32 {
    var text = String::new();
    var items = make();
    return 0;
}"#,
        true,
    );
    success(&output);
}

#[test]
fn expected_type_reaches_nested_constructors_and_method_arguments() {
    let (_, output) = compile(
        r#"import std;
using Option = std::Option;
using Vec = std::Vec;
func make() -> std::Option<std::Vec<i32>> {
    return std::Option { std::Vec::new() };
}
func accept(value: Vec<i32>) {}
func main() -> i32 {
    var a = make();
    var b: Option<Vec<i32>> = Option { Vec::new() };
    var lists = Vec<Vec<i32>>::new();
    lists.push(Vec::new());
    accept(Vec::new());
    return 0;
}"#,
        true,
    );
    success(&output);
}

fn success(result: &Output) {
    assert!(
        result.status.success(),
        "stdout={}\nstderr={}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
}

#[test]
fn lazy_pipe_consumption() {
    for source in [
        r#"
import std;
import std::pipe;
import std::builtin;
using _ = {std::pipe::map,std::pipe::skip,std::pipe::first,std::pipe::zip}
func main()->i32 {
    val guard = (x:u64)->u64 {
        if x>=3 {std::builtin::abort();}
        return x;
    };
    val empty = std::range(10, 20) | map(guard) | first(0) | std::Vec::from_iter;
    val limited = std::range(0, 20) | map(guard) | skip(1) | first(2) | std::Vec::from_iter;
    val skipped = std::range(0, 2) | skip(20) | std::Vec::from_iter;
    if empty.len()!=0 || skipped.len()!=0 || limited.len()!=2 {return 1;}
    val repeated = std::range(0, 3) | map((x:u64)->u64{return x%2;}) | zip(std::range(10,20)) | std::HashMap::from_iter;
    if repeated.len()!=2 || $repeated.get(cast<u64>(0)).unwrap()!=12 {return 2;}
    return 0;
}
"#,
        r#"
import std;
import std::pipe;
using _ = {std::pipe::map, std::pipe::filter, std::pipe::first}
func main()->i32 {
    val f=std::lambda((n:u64,x:u64)->u64{return x*n;},std::tuple!(cast<u64>(2)));
    val result=std::range(1,20) | map(f) | filter((x:$u64)->bool{return $x>6;}) | first(3) | std::Vec::from_iter;
    if result.len()!=3 {return 1;}
    return cast<i32>($result.at(2))-12;
}
"#,
        r#"
import std;
import std::pipe;
export unit Counter {pub n:u64;}
impl Counter {
    #[operator(CallMut)]#
    api func apply($mut self,x:u64)->u64 {
        self->n+=1;
        return self->n+x;
    }
}
func main()->i32 {
    val it=std::range(0,10) | std::pipe::map(Counter{0}) | std::pipe::first(3) | std::Vec::from_iter;
    return cast<i32>($it.at(2))-5;
}
"#,
    ] {
        success(&compile(source, true).1);
    }
}

#[test]
fn lazy_pipe_references_and_custom_iterators() {
    for source in [
        r#"
import std;
import std::pipe;
func main()->i32 {
    val v=std::vec!(1,2,3,4);
    val odds=v.iter() | std::pipe::filter((x:$$i32)->bool{return $$x%2==1;}) | std::Vec::from_iter;
    return $$odds.at(1)-3;
}
"#,
        r#"
import std;
import std::pipe;
func main()->i32 {
    var v=std::vec!(10,20,30);
    var it=v.iter_mut() | std::pipe::first(2);
    $it.next().unwrap() += 1;
    $it.next().unwrap() += 2;
    val out=v.iter() | std::pipe::map((x:$i32)->i32{return $x*2;}) | std::Vec::from_iter;
    return $out.at(0)+$out.at(1)-66;
}
"#,
        r#"
import std;
import std::pipe;
export unit Countdown {pub n:i32;}
impl Countdown {
    api func next($mut self)->std::Option<i32>{
     if self->n==0 {return std::Option{std::None{}};}
     self->n-=1;
     return std::Option{self->n};
    }
}
func main()->i32 {
 val a=Countdown{5} | std::pipe::first(2) | std::Vec::from_iter;
 return $a.at(1)-3;
}
"#,
        r#"
import std;
import std::pipe;
func main()->i32 {
 val v = std::vec!(10,20);
 val table = std::range(0, 10) | std::pipe::zip(v.iter()) | std::HashMap::from_iter;
 return $$table.get(cast<u64>(1)).unwrap()-20;
}
"#,
    ] {
        success(&compile(source, true).1);
    }
}


#[test]
fn lazy_pipe_example() {
    let source = include_str!("../crates/examples/sources/lazy_pipes.mml");
    for flags in [&[][..], &["--release"][..]] {
        let (_, output) = compile_with_flags(source, true, flags);
        success(&output);
        assert_eq!(String::from_utf8_lossy(&output.stdout).lines().last(), Some("items=[14, 16, 18] last=18 count=3"));
    }
}

#[test]
fn lazy_pipe_rejects_pairs_and_removed_map_alias() {
    let (_, output) = compile(r#"import std;
import std::pipe;
func main()->i32 {
    val table=std::range(0,2) | std::pipe::map((x:u64)->std::Pair<u64,u64>{return std::Pair{x,x};}) | std::HashMap::from_iter;
    return 0;
}"#, false);
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success() && err.contains("Tuple<K,V>") && !err.contains("ArenaIndex"), "{err}");
    let (_, output) = compile("import std; func main()->i32 { val x = std::map!({1,2}); return 0; }", false);
    assert!(!output.status.success());
}

#[test]
fn integer_literal_bases_share_evaluation_and_type_inference() {
    let (_, result) = compile(
        r#"
import std;
enum Mode(i32) { Idle(0b0), Active(0X2A) }
global const mask = 0xFF_00;
func main()->i32 {
    val data:[i32:0b11] = [0o7_55, 012, -0B1_010];
    val max:u64 = 0xFFFF_FFFF_FFFF_FFFF;
    const n = 1_000 + 0O10;
    val mode = Mode::Active;
    if (mode.value() != 42 || mask != 65280 || n != 1008) { return 1; }
    if (data[0] != 493 || data[0x1] != 12 || data[2] != -10) { return 2; }
    if (max != 18446744073709551615) { return 3; }
    return 0;
}
"#,
        true,
    );
    success(&result);
}

#[test]
fn reflection_units_own_nested_fields_and_code_source() {
    let (_, result) = compile(
        r#"
import std::reflection;
import std::meta;
import std::base;
import std::collection::vec;
using String = std::base::String;
using Vec = std::collection::vec::Vec;
using Attribute = std::reflection::Attribute;
using Variant = std::reflection::Variant;
func main()->i32 {
    var attrs = Vec<Attribute>::new();
    attrs.push(Attribute{String::from("token"), String::from("42")});
    var variants = Vec<Variant>::new();
    variants.push(Variant{String::from("Answer"), String::from("40 + 2"), attrs});
    var input = std::reflection::Enum{
        String::from("Token"), String::from("demo::Token"), true,
        String::from("i32"), variants, Vec<Attribute>::new()
    };
    if (input.variants.at(0)->attributes.at(0)->args.len() != 2) { return 1; }
    var output = std::reflection::Code<std::reflection::Module>{String::from("unit A {}")};
    if (output.source.len() != 9) { return 2; }
    return 0;
}
"#,
        true,
    );
    success(&result);
}

#[test]
fn native_str_operations_fold_constants_and_run() {
    let (_, result) = compile(
        r#"
func same(left:str,right:str)->bool{return str::eq(left,right);}
func byte(text:str,index:u64)->u8{return str::at(text,index);}
func slice(text:str,start:u64,length:u64)->str{return str::view(text,start,length);}
func main()->i32 {
    const text = str::view("a中\0b",1,4);
    const first = str::at(text,0);
    const equal = str::eq(text,"中\0");
    if(!equal || first!=cast<u8>(228)){return 1;}
    if(!same(slice("a中\0b",1,4),text) || same(text,"中")){return 2;}
    if(byte(text,3)!=cast<u8>(0) || !same(slice("",0,0),"")){return 3;}
    return 0;
}
"#,
        true,
    );
    success(&result);
    for invalid in [
        "const bad=str::at(\"\",0);",
        "const bad=str::view(\"中\",1,1);",
    ] {
        let (_, result) = compile(&format!("func main()->i32{{{invalid}return 0;}}"), false);
        assert!(!result.status.success(), "{invalid}");
    }
}

#[test]
fn vec_accepts_resource_elements_and_compiles_growth() {
    let (_, result) = compile(
        r#"
import std;
import std::mem;
unit Boxed { pub p:res $mut i32; }
#[unsafe]#
func main() -> i32 {
    var items = std::Vec<Boxed>::new();
    items.push(Boxed{std::mem::alloc<i32>(1)});
    items.push(Boxed{std::mem::alloc<i32>(1)});
    val first = items.get(0);
    val second = items.get_mut(1);
    for $item in items.iter() {
        val value = $(item->p);
    }
    for $mut item in items.iter_mut() {
        $(item->p) = 42;
    }
    return 0;
}
"#,
        false,
    );
    success(&result);
}
#[test]
fn macro_failure_reports_independent_unit_layout_error() {
    let (_, result) = compile(
        r#"import std;
unit K { one:One; }
unit One { k:K; }
func main() { std::print!(); }"#,
        false,
    );
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("expects at least 1 arguments"), "{stderr}");
    assert!(
        stderr.contains("Recursive by-value Unit layout"),
        "{stderr}"
    );
}

#[test]
fn compiler_macro_module_requires_explicit_import() {
    let source = "import std; macro func test!(args:std::meta::Args<std::fmt::Display>) {} func main() { test!(1); }";
    let (_, result) = compile(source, false);
    assert!(!result.status.success());
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stderr.contains("requires `import std::meta;`"), "{stderr}");
    success(&compile(&format!("import std::meta; {source}"), false).1);
}

#[test]
fn iterator_loops_support_values_references_mutation_and_range_edges() {
    let source = r#"
import std;
unit Cursor { pub slot:$mut u64; pub more:bool; }
impl Cursor {
    pub func has_next($self) -> bool { return self->more; }
    pub func to_next($mut self) { self->more = false; }
    pub func get_ref($self) -> $u64 { return self->slot; }
    pub func get_mut($mut self) -> $mut u64 { return self->slot; }
}
func main() -> i32 {
    var total:u64 = 0;
    var range:std::RangeIter = std::range(cast<u64>(0), cast<u64>(4));
    for e in range {
        if (e == 2) { continue; }
        total = total + e;
    }
    for e in std::range_step(cast<u64>(1), cast<u64>(6), cast<u64>(2)) { total = total + e; }
    var value:u64 = 4;
    var read_cursor = Cursor{@mut value, true};
    for $e in @mut read_cursor { if ($e != 4) { return 3; } }
    var cursor = Cursor{@mut value, true};
    for $mut e in @mut cursor { $e = $e + cast<u64>(2); }
    for e in std::range_step(cast<u64>(0), cast<u64>(1), cast<u64>(0)) { return 1; }
    for e in std::range_step(u64::max() - cast<u64>(1), u64::max(), cast<u64>(2)) { total = total + cast<u64>(1); }
    if (total != 14 || value != 6 || cursor.more) { return 2; }
    return 0;
}
"#;
    success(&compile(source, true).1);
    let (_, invalid) = compile(
        &source.replace("for e in std::range_step", "for $mut e in std::range_step"),
        false,
    );
    assert!(!invalid.status.success());
    assert!(String::from_utf8_lossy(&invalid.stderr).contains("for requires IterMut<T>"));
    for replacement in [
        "pub func get_mut($self) -> $mut u64 { return self->slot; }",
        "pub func get_mut($mut self) -> $u64 { return self->slot; }",
        "",
    ] {
        let invalid = source
            .replace("get_ref($self) -> $u64", "get_ref($self) -> $mut u64")
            .replace(
                "pub func get_mut($mut self) -> $mut u64 { return self->slot; }",
                replacement,
            );
        let (_, result) = compile(&invalid, false);
        assert!(!result.status.success());
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            stderr.contains("for requires IterMut<T>") && stderr.contains("get_mut"),
            "{stderr}"
        );
    }
}

#[test]
fn iterator_value_and_borrow_modes_are_distinct() {
    for (body, expected) in [
        ("val v=std::vec!(1); for e in v.iter() {}", "IterValue<T>"),
        ("var v=std::vec!(1); for e in v.iter_mut() {}", "IterValue<T>"),
        ("val v=std::vec!(1); val it=v.iter_val(); val n=v.len();", "moved value"),
        ("var m=std::HashMap<i32,i32>::new(); for p in m.iter_mut() { $p._0=4; }", "not writable"),
        ("var s=std::HashSet<i32>::new(); s.iter_mut();", "Unknown interface"),
        ("var h=std::BinaryHeap<i32>::new(); h.iter_mut();", "Unknown interface"),
    ] {
        let (_, out) = compile(&format!("import std;func main(){{{body}}}"), false);
        let error = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && error.contains(expected), "{body}: {error}");
    }
}

#[test]
fn iterator_constraints_each_accept_the_minimal_protocol() {
    for (bound, method) in [
        ("Iter", ""),
        (
            "IterValue<i32>",
            "impl Cursor { pub func get_value($mut self) -> i32 { return self->item; } }",
        ),
        (
            "IterRef<i32>",
            "impl Cursor { pub func get_ref($self) -> $i32 { return @self->item; } }",
        ),
        (
            "IterMut<i32>",
            "impl Cursor { pub func get_mut($mut self) -> $mut i32 { return @mut self->item; } }",
        ),
    ] {
        let source = format!(
            r#"
import std::collection;
unit Cursor {{ pub item:i32; }}
impl Cursor {{
    pub func has_next($self) -> bool {{ return true; }}
    pub func to_next($mut self) {{ self->item = self->item + 1; }}
}}
{method}
func<I: std::collection::iter::{bound}> ready(value:I) -> bool {{ return value.has_next(); }}
func main() -> i32 {{ if (ready<Cursor>(Cursor{{0}})) {{ return 0; }} return 1; }}
"#
        );
        success(&compile(&source, false).1);
    }
}

#[test]
fn parameterized_requirements_instantiate_iterator_and_nested_bounds() {
    let source = r#"
import std::collection;
import std::meta;
generic Integer(T) = std::meta::is_integer(T);
generic Item(S, T) = Integer(T) && interface S { func get($self) -> T; }
generic Wrapped(S, I, T) = Item(I, T) && interface S { func inner($self) -> I; }
unit Counter { pub current:i32; }
impl Counter {
    pub func has_next($self) -> bool { return true; }
    pub func to_next($mut self) { self->current = self->current + 1; }
    pub func get_ref($self) -> $i32 { return @self->current; }
    pub func get_value('$mut self) -> 'i32 { return self->current; }
    pub func get($self) -> i32 { return self->current; }
}
unit Outer { pub counter: Counter; }
impl Outer {
    pub func inner($self) -> Counter { return self->counter; }
}
func<T, I: std::collection::iter::IterValue<T>> read(var value:I) -> T { return value.get_value(); }
func<O: Wrapped<Counter, i32>> valid(value:O) -> i32 { var counter = value.inner(); return counter.get(); }
func main() -> i32 { return read<i32, Counter>(Counter{42}) + valid<Outer>(Outer{Counter{1}}) - 43; }
"#;
    success(&compile(source, true).1);

    for (source, message) in [
        (source.replace("IterValue<T>", "IterMut<T>"), "get_value"),
        (
            source.replace("read<i32, Counter>", "read<i64, Counter>"),
            "expected `i64`",
        ),
        (
            source.replace("Wrapped<Counter, i32>", "Wrapped<Counter, f64>"),
            "is_integer",
        ),
        (source.replace("IterValue<T>", "IterValue"), "generic"),
        (
            "generic A(T) = B(T); generic B(T) = A(T); func<T:A> use_a(x:T){} func main(){use_a(1);}".into(),
            "cyclic",
        ),
    ] {
        let (_, result) = compile(&source, false);
        assert!(!result.status.success(), "{source}");
        let diagnostic = String::from_utf8_lossy(&result.stderr);
        assert!(diagnostic.to_lowercase().contains(message), "{diagnostic}");
    }
}

#[test]
fn first_byte_returns_unsigned_utf8_bytes_without_importing_std() {
    let (_, result) = compile(
        r#"
func first(text: str) -> u8 { return text.first_byte(); }
func main() -> i32 {
    const plus: u8 = "+".first_byte();
    const limit: i32 = i32::max();
    var backing: [i8: 1] = "x";
    var empty = str::from_parts(@backing[0], 0);
    if (plus != 43 || "中".first_byte() != 228 || limit != 2147483647) { return 1; }
    if (first("+") != plus || first("中") != 228 || first(empty) != 0) { return 2; }
    return 0;
}
"#,
        true,
    );
    success(&result);
}

#[test]
fn standard_library_hides_writer_and_validates_macros() {
    for (source, message) in [
        (
            "import std::fmt;func main(){std::fmt::println!();}",
            "expects at least 1 arguments",
        ),
        (
            "import std;func main(){std::println!();}",
            "expects at least 1 arguments",
        ),
        (
            "import std::fmt;func main(){var x:std::fmt::FormatWriter=0;}",
            "Unknown type",
        ),
        (
            "import std::fmt;func main(){std::fmt::signed(1);}",
            "Unknown function",
        ),
        (
            "import std;func main(){var bytes:[i8:2]=\"{}\";var pattern=str::mut_from_parts(@mut bytes[0],2);var x=std::format!(pattern,1);}",
            "compile-time string",
        ),
        (
            "import std;unit Missing{}func main(){var x=std::format!(\"{}\",Missing{});}",
            "does not satisfy",
        ),
        (
            "import std::fmt;using hidden=std::fmt::FormatWriter;func main(){var x:hidden=0;}",
            "Unknown using target `std::fmt::FormatWriter`",
        ),
    ] {
        let (_, result) = compile(source, false);
        assert!(!result.status.success(), "{source}");
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains(message), "{source}\n{stderr}");
    }
}

#[test]
fn standard_library_modules_run_together() {
    for (name, source) in [
        ("pipe", include_str!("std_cases/pipe.mml")),
        ("group", include_str!("std_cases/group.mml")),
        ("iter_val", include_str!("std_cases/iter_val.mml")),
        ("collections", include_str!("std_cases/collections.mml")),
        ("drop", include_str!("std_cases/collection_drop.mml")),
        ("reflect", include_str!("std_cases/reflect.mml")),
        ("fmt", include_str!("std_cases/fmt.mml")),
        ("fs", include_str!("std_cases/fs.mml")),
        ("sync", include_str!("std_cases/sync.mml")),
    ] {
        let (_, result) = compile(source, true);
        success(&result);
        let out = String::from_utf8_lossy(&result.stdout).replace("\r\n", "\n");
        if name == "drop" {
            let mut drops: Vec<_> = out
                .lines()
                .filter_map(|line| line.strip_prefix("drop "))
                .collect();
            drops.sort_unstable();
            assert_eq!(drops, ["1", "10", "11", "2", "3", "4", "5", "6", "7", "8", "9"], "{out}");
        }
        if name == "reflect" {
            assert!(out.ends_with("[7, 42]\n[5: 6] Mode(9)\nMode(1)[]"), "{out}");
        }
        if name == "fmt" {
            assert!(out.ends_with("1f1F\n"), "{out}");
            assert!(String::from_utf8_lossy(&result.stderr).contains("10111"));
        }
    }
}

#[test]
fn format_macros_distinguish_malformed_patterns_and_argument_counts() {
    let syntax = "Invalid format string";
    let count = "Format argument count mismatch";
    for (call, expected) in [
        (r#"std::print!("{} {}", 1)"#, "expected 2, got 1"),
        (r#"std::println!("{}")"#, "expected 1, got 0"),
        (r#"var x = std::format!("{} {}", 1)"#, "expected 2, got 1"),
        (r#"std::eprint!("{{}}", 42)"#, "expected 0, got 1"),
        (r#"var x = std::format!("{", 1)"#, syntax),
        (r#"var x = std::format!("}")"#, syntax),
        (r#"std::println!("{name}", 1)"#, syntax),
        (r#"std::println!("{:q}", 1)"#, syntax),
        (r#"std::print!("{:x}")"#, "expected 1, got 0"),
        (r#"std::eprintln!("{} {")"#, syntax),
    ] {
        let source = format!("import std;func main(){{{call};}}");
        let (_, result) = compile(&source, false);
        let stdout = String::from_utf8_lossy(&result.stdout);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(!result.status.success(), "{source}");
        assert!(stdout.contains(expected), "{source}\n{stdout}\n{stderr}");
        assert_eq!(stdout.contains(syntax), expected == syntax, "{stdout}");
        assert_eq!(stdout.contains(count), expected != syntax, "{stdout}");
        assert!(stderr.contains("main.mml:"), "{stderr}");
        assert!(!stderr.contains("precondition returned false"), "{stderr}");
    }
}
#[test]
fn standard_aliases_views_and_custom_macros_generate_valid_ir() {
    let (root, result) = compile(
        r#"
import std;
import std::base;
import std::fmt;
using format=std::format;
export unit Point{pub x:i32;}
impl Point {
    api func format($self)->std::String{return format!("Point({})",self->x);}
}
func main()->i32{
    var s:std::String=std::String::from("hello");
    s.append(" world");
    val view=s.view();
    var result:std::String=format!("{} {} {} {} {}",Point{42},cast<f32>(1.5),cast<u64>(18446744073709551615),false,view);
    return 0;
}"#,
        false,
    );
    success(&result);
    let std_ir = root.path()
        .join("build/ll/debug")
        .join(mlc_manifest::Target::default().triplet())
        .join("std");
    let ir = fs::read_to_string(std_ir.join("fmt.ll")).unwrap();
    let floats = fs::read_to_string(std_ir.join("fmt/float.ll")).unwrap();
    assert!(!ir.contains("snprintf") && !floats.contains("snprintf"));
    assert!(floats.contains("_ecvt_s"), "{floats}");
    assert!(ir.contains("fwrite"), "{ir}");
    assert!(!ir.contains("putchar"), "{ir}");
}
#[test]
#[ignore = "Requires bundled ld.lld and runtime beside mlc"]
fn strings_and_format_macros_run_with_expected_values() {
    let (_, result) = compile(
        r#"
import std;
import std::base;
import std::fmt;
import c_std::io;
using format=std::format;
func next(p:$mut i32)->i32{$p=$p+1;return $p;}
export unit Point{pub x:i32;}
impl Point {
    api func format($self)->std::String{return format!("Point({})",self->x);}
}
#[unsafe]# func main()->i32{
    var calls=0;
    var empty=std::String::new();
    if(!empty.is_empty()){return 1;}
    var view:str="中\0文";
    if(str::len(view)!=cast<u64>(7)){return 2;}
    var text:std::String=std::String::from("hello");
    text.append(" world");
    for i in std::range(cast<u64>(0), cast<u64>(100)){text.append("!");}
    if(text.len()!=cast<u64>(111)){return 3;}
    var copy=text.clone();
    if(copy.len()!=text.len()){return 4;}
    const pattern="{}|{}|{}|{}|{}|{}";
    var result:std::String=format!(pattern,Point{42},cast<f32>(1.5),cast<u64>(18446744073709551615),false,"中",next(@mut calls));
    if(calls!=1){return 5;}
    c_std::io::printf(const_c_str("%s\n"),result.as_ptr());
    var escaped=std::format!("{{ok}} and no arguments");
    c_std::io::printf(const_c_str("%s\n"),escaped.as_ptr());
    return 0;
}"#,
        true,
    );
    success(&result);
    let output = String::from_utf8(result.stdout)
        .unwrap()
        .replace("\r\n", "\n");
    assert!(
        output.contains("Point(42)|1.5|18446744073709551615|false|中|1\n"),
        "{output}"
    );
    assert!(output.contains("{ok} and no arguments\n"), "{output}");
}

#[test]
#[ignore = "Requires bundled ld.lld and runtime beside mlc"]
fn print_macros_write_formatted_bytes_and_newlines() {
    let (_, result) = compile(
        r#"
import std;
using print=std::print;
using println=std::println;
func next(p:$mut i32)->i32{$p=$p+1;return $p;}
func main()->i32 {
    var calls=0;
    print!("prefix:");
    println!("{} {} {} 100%",next(@mut calls),"中文",true);
    println!("");
    std::print!("{{{}}}",42);
    std::println!("\0end");
    if(calls!=1){return 1;}
    return 0;
}
"#,
        true,
    );
    success(&result);
    let output = String::from_utf8(result.stdout)
        .unwrap()
        .replace("\r\n", "\n");
    assert!(
        output.contains("prefix:1 中文 true 100%\n\n{42}\0end\n"),
        "{output:?}"
    );
}

#[test]
fn mutable_str_views_require_writable_backing_and_preserve_the_capability() {
    let (_, result) = compile(
        r#"
func part(text:mut str)->mut str{return str::mut_view(text,1,1);}
func main()->i32{
    var bytes:[i8:2]="ab";
    val text=str::mut_from_parts(@mut bytes[0],2);
    var tail=part(text);
    tail=str::mut_view(tail,0,1);
    val readonly:str=str::view(tail,0,1);
    bytes[1]=cast<i8>(99);
    if(!str::eq(readonly,"c")){return 1;}
    return 0;
}
"#,
        true,
    );
    success(&result);
    for source in [
        r#"func main(){var bad=str::mut_view("a",0,1);}"#,
        r#"func main(){var bad:mut str="a";}"#,
        r#"func main(){var bad=str::mut_from_parts(str::as_ptr("a"),1);}"#,
        r#"func main(){var b:[i8:1]="a";val m=str::mut_from_parts(@mut b[0],1);var bad=str::mut_view(str::view(m,0,1),0,1);}"#,
        r#"func main(){var b:[i8:1]="a";val m=str::mut_from_parts(@mut b[0],1);var bad:mut str=str::view(m,0,1);}"#,
        r#"func take(value:mut str){}func main(){take("a");}"#,
        r#"func replace(value:$mut str){}func main(){var b:[i8:1]="a";var m=str::mut_from_parts(@mut b[0],1);replace(@mut m);}"#,
    ] {
        let (_, result) = compile(source, false);
        assert!(!result.status.success(), "{source}");
    }
}

#[test]
fn native_str_rejects_immutable_assignment_and_implicit_pointers() {
    for source in [
        r#"func main(){var text:str=42;}"#,
        r#"func main(){var invalid="x"+"y";}"#,
        r#"func change(text:str){text="changed";}func main(){}"#,
        r#"func main(){var text:str="a";text="b";}"#,
        r#"func main(){var text:str="a";var writable=@mut text;}"#,
        r#"func main(){var bytes:[i8:2]=[65,0];var text:str=bytes;}"#,
        r#"func main(){var pointer:const $i8="hello";}"#,
        r#"func take(value:const $i8){}func main(){take("hello");}"#,
        r#"func dynamic()->str{return "hello";}func main(){const text:str=dynamic();}"#,
        r#"func dynamic()->str{return "hello";}func main(){var text:const str=dynamic();}"#,
        r#"func main(){var text:mut str="a";text=7;}"#,
        r#"import std;import std::meta;macro func custom!(pattern:str,args:std::meta::Args<std::fmt::Display>){std::println!("ok");}func dynamic()->str{return "x";}func main(){custom!(dynamic());}"#,
    ] {
        let (_, result) = compile(source, false);
        assert!(!result.status.success(), "unexpectedly accepted: {source}");
        let errors = String::from_utf8_lossy(&result.stderr);
        assert!(!errors.is_empty(), "{source}: missing diagnostic");
        assert!(!errors.contains("panicked"), "{source}: {errors}");
    }
}
#[test]
#[ignore = "Requires bundled ld.lld and runtime beside mlc"]
fn native_str_literals_parameters_lengths_and_explicit_c_pointers_run() {
    let (_, result) = compile(
        r#"
import std;
import c_std::io;
using Text=str;
global val global_pattern:str="{}:{}";
import std::meta;
macro func line!(pattern:str,args:std::meta::Args<std::fmt::Display>) {
    std::println!(pattern);
}
func length(text:str)->u64{return str::len(text);}
func borrowed_length(text:$str)->u64{return str::len($text);}
#[unsafe]# func emit(text:str){c_std::io::printf(const_c_str("%s"),const_c_str(text));}
func main()->i32 {
    var text:str="中\0文";
    val alias:Text=text;
    const size:u64=str::len("中\0文");
    if(size!=cast<u64>(7)){return 1;}
    if(length(alias)!=size){return 2;}
    val borrowed=@text;
    if(borrowed_length(borrowed)!=size){return 6;}
    val c_text=const_c_str(alias);
    if(c_text[3]!=cast<i8>(0)){return 3;}
    if(c_text[7]!=cast<i8>(0)){return 4;}
    if(str::len("")!=cast<u64>(0)){return 5;}
    emit("C: ");
    var pattern:Text="{}:{}";
    std::println!(pattern,"native",42);
    std::println!(global_pattern,"global",7);
    line!("nested");
    std::println!("{}",text);
    return 0;
}
"#,
        true,
    );
    success(&result);
    let output = String::from_utf8(result.stdout)
        .unwrap()
        .replace("\r\n", "\n");
    assert!(
        output.contains("C: native:42\nglobal:7\nnested\n中\0文\n"),
        "{output:?}"
    );
}

#[test]
#[ignore = "Requires bundled ld.lld and runtime beside mlc"]
fn composed_numeric_and_display_constraints_run() {
    let (_, result) = compile(
        r#"
import std;
import std::fmt;
import std::meta;
generic PrintableInteger(T) = std::fmt::Display(T) && (Wide(T) && Integer(T));
generic Integer(T) = std::meta::is_integer(T);
generic Wide(T) = std::meta::min_bits(T, 32);
func<T:PrintableInteger> twice(value:T)->T{return value+value;}
func main()->i32 {
    std::println!("answer={}",twice(21));
    return 0;
}
"#,
        true,
    );
    success(&result);
    let output = String::from_utf8(result.stdout)
        .unwrap()
        .replace("\r\n", "\n");
    assert!(output.contains("answer=42\n"), "{output}");
}

#[test]
#[ignore = "Requires bundled ld.lld and runtime beside mlc"]
fn primitive_formatters_roundtrip_with_minimum_precision_and_handle_ieee_edges() {
    let mut source = String::from(
        r#"
import std;
import c_std::io;
import c_std::runtime;
import c_std::lib;
import std::mem;
func significant_digits(text:str)->u64 {
    var index:u64=0; var digits:u64=0; var significant:u64=0;
    while(index<str::len(text)) {
        val byte=str::at(text,index);
        if(byte=="e".first_byte()){break;}
        if(byte>="0".first_byte() && byte<="9".first_byte()) {
            if(byte!="0".first_byte() || digits!=0){digits=digits+1;}
            if(byte!="0".first_byte()){significant=digits;}
        }
        index=index+1;
    }
    return significant;
}
#[unsafe]#
func check_float(bits:u64,wanted:u64)->i32 {
    var value:f64=0.0;
    val slot=std::mem::address<u64>(std::mem::get_addr(@mut value));$slot=bits;
    var actual=std::format!("{}",value);
    var marker:i8=0; var end=@mut marker;
    val parsed=c_std::lib::strtod(actual.as_ptr(),@mut end);
    if($(std::mem::address<u64>(std::mem::get_addr(@parsed)))!=bits || significant_digits(actual.view())!=wanted){
        c_std::io::printf(const_c_str("float bits=%llu actual=%s expected precision=%llu\n"),bits,actual.as_ptr(),wanted);
        return 1;
    }
    return 0;
}
#[unsafe]#
func check_float32(bits:u32,wanted:u64)->i32 {
    var value:f32=cast<f32>(0.0);
    val slot=std::mem::address<u32>(std::mem::get_addr(@mut value));$slot=bits;
    var actual=std::format!("{}",value);
    var marker:i8=0; var end=@mut marker;
    val parsed=c_std::lib::strtof(actual.as_ptr(),@mut end);
    if($(std::mem::address<u32>(std::mem::get_addr(@parsed)))!=bits || significant_digits(actual.view())!=wanted){
        c_std::io::printf(const_c_str("float32 bits=%u actual=%s expected precision=%llu\n"),bits,actual.as_ptr(),wanted);
        return 1;
    }
    return 0;
}
#[unsafe]# func check_integer(bits:u64)->i32 {
    var actual_unsigned=std::format!("{}",bits);
    val signed_value=cast<i64>(bits);
    var actual_signed=std::format!("{}",signed_value);
    var expected:[i8:32]="";
    c_std::runtime::snprintf(@mut expected[0],cast<u64>(32),const_c_str("%llu"),bits);
    if(c_std::runtime::strcmp(actual_unsigned.as_ptr(),@expected[0])!=0){return 2;}
    c_std::runtime::snprintf(@mut expected[0],cast<u64>(32),const_c_str("%lld"),signed_value);
    if(c_std::runtime::strcmp(actual_signed.as_ptr(),@expected[0])!=0){return 3;}
    return 0;
}
#[unsafe]#
func special(bits:u64,expected:str)->i32 {
    var value:f64=0.0;
    val slot=std::mem::address<u64>(std::mem::get_addr(@mut value));$slot=bits;
    var actual=std::format!("{}",value);
    if(c_std::runtime::strcmp(actual.as_ptr(),const_c_str(expected))!=0){return 4;}
    return 0;
}
#[unsafe]# func main()->i32 {
    var integers=std::format!("{} {} {} {} {} {} {} {}",cast<i8>(128),cast<u8>(255),cast<i16>(32768),cast<u16>(65535),cast<i32>(2147483648),cast<u32>(4294967295),cast<i64>(9223372036854775808),cast<u64>(18446744073709551615));
    if(c_std::runtime::strcmp(integers.as_ptr(),const_c_str("-128 255 -32768 65535 -2147483648 4294967295 -9223372036854775808 18446744073709551615"))!=0){return 5;}
    var escapes=std::format!("a{{b{}c}}d{{}}",42);
    if(c_std::runtime::strcmp(escapes.as_ptr(),const_c_str("a{b42c}d{}"))!=0){return 6;}
"#,
    );
    let precision = |scientific: String| {
        scientific
            .split('e')
            .next()
            .unwrap()
            .bytes()
            .filter(u8::is_ascii_digit)
            .skip_while(|byte| *byte == b'0')
            .count()
    };
    let mut edges = vec![
        0_u64,
        1,
        2,
        0x000f_ffff_ffff_ffff,
        0x0010_0000_0000_0000,
        0x7fef_ffff_ffff_ffff,
    ];
    for value in [
        0.1_f64, 0.5, 1.0, 1.5, 1e-5, 1e-4, 1e16, 1e17, 1e100, 1e-100,
    ] {
        edges.extend([value.to_bits() - 1, value.to_bits(), value.to_bits() + 1]);
    }
    for bits in edges {
        for bits in [bits, bits | (1_u64 << 63)] {
            let digits = precision(format!("{:e}", f64::from_bits(bits)));
            source.push_str(&format!(
                "if(check_float(cast<u64>({bits}),cast<u64>({digits}))!=0){{return 7;}}\n"
            ));
        }
    }
    for magnitude in [
        0_u32,
        1,
        2,
        0x007f_ffff,
        0x0080_0000,
        0x7f7f_ffff,
        0.1_f32.to_bits(),
    ] {
        for bits in [magnitude, magnitude | (1_u32 << 31)] {
            let digits = precision(format!("{:e}", f32::from_bits(bits)));
            source.push_str(&format!(
                "if(check_float32(cast<u32>({bits}),cast<u64>({digits}))!=0){{return 10;}}\n"
            ));
        }
    }
    let mut random = 0x1234_5678_9abc_def0_u64;
    for _ in 0..256 {
        random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
        if random & 0x7ff0_0000_0000_0000 != 0x7ff0_0000_0000_0000 {
            let digits = precision(format!("{:e}", f64::from_bits(random)));
            source.push_str(&format!(
                "if(check_float(cast<u64>({random}),cast<u64>({digits}))!=0){{return 8;}}\n"
            ));
        }
        source.push_str(&format!(
            "if(check_integer(cast<u64>({random}))!=0){{return 9;}}\n"
        ));
        let bits = random as u32;
        if bits & 0x7f80_0000 != 0x7f80_0000 {
            let digits = precision(format!("{:e}", f32::from_bits(bits)));
            source.push_str(&format!(
                "if(check_float32(cast<u32>({bits}),cast<u64>({digits}))!=0){{return 10;}}\n"
            ));
        }
    }
    for (bits, expected) in [
        (0x7ff0_0000_0000_0000_u64, "inf"),
        (0xfff0_0000_0000_0000, "-inf"),
        (0x7ff8_0000_0000_0000, "nan"),
        (0xfff8_0000_0000_0000, "-nan"),
    ] {
        source.push_str(&format!(
            "if(special(cast<u64>({bits}),\"{expected}\")!=0){{return 11;}}\n"
        ));
    }
    source.push_str("std::println!(\"numeric formatting verified\");return 0;}");
    let (_, result) = compile(&source, true);
    success(&result);
    assert!(String::from_utf8_lossy(&result.stdout).contains("numeric formatting verified"));
}

#[test]
fn scientific_notation_uses_minimal_exponents() {
    let (_, result) = compile(
        r#"import std;
func main()->i32 { std::println!("{} {}", 1.0e-7, 1.0e300); return 0; }"#,
        true,
    );
    success(&result);
    assert!(
        String::from_utf8_lossy(&result.stdout)
            .lines()
            .any(|line| line == "1e-7 1e300")
    );
}

#[test]
fn runtime_safety_reports_reason_without_location() {
    for (body, reason) in [
        ("var a=[1,2]; var i=2; a[i]=1;", "array index out of bounds"),
        ("var y=0; var x=1/y;", "division by zero"),
        ("var x:u32=1; var y:u32=0; x %= y;", "division by zero"),
        (
            "var x=(-2147483647-1); var y=-1; x /= y;",
            "signed division overflow (MIN / -1)",
        ),
        (
            "var x=(-2147483647-1); var y=-1; var r=x%y;",
            "signed remainder overflow (MIN % -1)",
        ),
    ] {
        let (_, result) = compile(&format!("func main()->i32 {{\n{body}\nreturn 0;}}"), true);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success()
                && stderr
                    .lines()
                    .any(|line| line == format!("[Safe] {reason}")),
            "{body}: {stderr}"
        );
    }
}

#[test]
fn owned_receivers_and_result_payloads() {
    for source in [
        r#"unit Point { pub x:i32; }
impl Point {
    pub func read($self)->i32 {return self->x;}
    pub func inc($mut self){self->x+=1;}
    pub func get(self)->i32{return self.x;}
    pub func bumped(mut self)->Point{self.x+=10;return self;}
}
func main()->i32{var a=Point{1};a.inc();val b=a.bumped(); return b.get()+a.read()-14;}"#,
        r#"import std;
func make()->std::Result<std::String,i32>{return std::Result{std::String::from("moved")};}
func main()->i32{var r=make();var a=r.unwrap();std::println!("{}",a);return 0;}"#,
    ] {
        let (_, result) = compile(source, true);
        success(&result);
    }
}

#[test]
fn result_alias_resolves_through_std() {
    let (_, result) = compile(
        r#"
import std;
unit Err { pub code:i32; }
func main()->i32 {
    val value = std::Result<i32,Err>{42};
    match (payload = @value) {
        i32 => { return $payload - 42; },
        std::Failure => { return payload->error.code; }
    }
    return 1;
}
"#,
        true,
    );
    success(&result);
}

#[test]
fn vectors_keep_forward_and_recursive_element_types() {
    let (_, result) = compile(
        r#"
import std;
unit A { pub items:std::Vec<B>; }
unit B { pub n:i32; }
unit Node { pub kids:std::Vec<Node>; }
union JsonValue = i32 | std::Vec<JsonValue>;
func main()->i32 {
    var children = std::Vec<JsonValue>::new();
    children.push(JsonValue{42});
    val tree = JsonValue{children};
    match (items = @tree) {
        std::Vec<JsonValue> => { if (items->len() != 1) {return 2;} },
        _ => {return 3;}
    }
    var a = A{std::Vec<B>::new()};
    a.items.push(B{1});
    var root = Node{std::Vec<Node>::new()};
    root.kids.push(Node{std::Vec<Node>::new()});
    if (root.kids.len() != a.items.len()) {return 1;}
    return 0;
}
"#,
        true,
    );
    success(&result);
}

#[test]
fn match_payload_used_in_format_is_not_unused() {
    let (_, result) = compile(
        r#"
import std;
union Instruction = i32 | bool;
func main()->i32 {
    val instr = Instruction{42};
    match (payload = @instr) {
        i32 => { val text = std::format!("{}", $payload); std::println!("{}", text); },
        bool => { return 1; }
    }
    return 0;
}
"#,
        true,
    );
    success(&result);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(
        !stderr.contains("Variable `payload` is never used"),
        "{stderr}"
    );
}

#[test]
fn string_and_vec_operators_preserve_their_inputs() {
    let (_, result) = compile(
        r#"
import std;
func main()->i32 {
    val a=std::String::from("a");
    var b=std::String::from("b");
    var c=a+b;
    if (!(c==std::String::from("ab"))) { return 1; }
    $c[0]=$b[0];
    if ($c[0]==$a[0]) {return 2;}
    var x=std::Vec<i32>::new();
    x.push(5);
    val y=x+x;
    if ($y[1]!=5 || x==y) {return 3;}
    $x[0]=7;
    if ($y[0]!=5 || !(x==x)) {return 4;}
    var s=std::Vec<std::String>::new();
    s.push(std::String::from("x"));
    var t=s+s;
    if (!(s==s) || !($t[1]==$s[0])) {return 5;}
    return 0;
}
"#,
        true,
    );
    success(&result);
}

#[test]
fn vec_grows_and_supports_explicit_indexed_access() {
    let source = r#"
import std;
import std::builtin;

func main() -> i32 {
    const zero: u64 = 0;
    const one: u64 = 1;
    const two: u64 = 2;
    var values = std::Vec<i32>::new();
    for $value in values.iter() {
        return 3;
    }
    for $mut value in values.iter_mut() {
        return 4;
    }
    values.push(10);
    values.push(20);
    values.set(one, 32);
    if (!std::builtin::is_debug() || values.len() != two) {
        return 1;
    }
    for $mut value in values.iter_mut() {
        $value = $value + 1;
    }
    for $value in values.iter_mut() {
        if ($value != 11 && $value != 33) { return 5; }
    }
    var sum = 0;
    for $value in values.iter() {
        sum = sum + $value;
    }
    val owned = std::vec!(11,33);
    for value in owned.iter_val() {
        sum = sum + value;
    }
    for $value in values.iter_mut() {
        sum = sum + $value;
    }
    if (sum != 132) {
        return 2;
    }
    val left = values.get(zero);
    val right = values.get(one);
    var result:i32 = 0;
    match (item = @left) {
        $i32 => { result = $($item); },
        _ => { return 5; }
    }
    match (item = @right) {
        $i32 => { return result + $($item) - 44; },
        _ => { return 6; }
    }
}
"#;
    success(&compile(source, true).1);
    let release = source.replace("!std::builtin::is_debug()", "std::builtin::is_debug()");
    success(&compile_with_flags(&release, true, &["--release"]).1);

    let out_of_bounds = source.replace("values.get(one)", "values.get(two)");
    let (_, invalid) = compile(&out_of_bounds, true);
    assert!(!invalid.status.success());
}

#[test]
fn str_to_string_copies_the_entire_view() {
    let (_, result) = compile(
        r#"import std;
func main() -> i32 {
    val view: str = "中\0x";
    var owned = view.to_string();
    owned.append("!");
    if owned.len() != cast<u64>(6) { return 1; }
    if str::len(view) != cast<u64>(5) { return 2; }
    if !"".to_string().is_empty() { return 3; }
    return 0;
}"#,
        true,
    );
    success(&result);
}

#[test]
fn string_concat_accepts_formatted_temporary() {
    let (_, result) = compile(
        r#"import std; func main(){var a=std::String::from("left");a.concat(std::format!(" {}", 42));std::println!("{}",a.view());}"#,
        true,
    );
    success(&result);
    assert!(String::from_utf8_lossy(&result.stdout).contains("left 42"));
}

#[test]
fn macro_args_forward_only_proven_shared_reads() {
    let (_, result) = compile(
        r#"
import std;
import std::meta;
import std::fmt;
#[no_warning]# macro func update!(args:std::meta::Args) {
    var hidden=1;
    static for arg in args {
        static if std::meta::require_ref_check(arg, std::fmt::Display) {
            $arg=hidden;
        }
    }
}
func main()->i32 {
    var t=std::sum!(1,3,4,42,525,2,52,52,5,123,21313,1231312,35345,435346);
    std::println!("Sum: {}",t);
    val s=@mut t;
    std::println!("Sum: {}",s);
    var n=0;
    val w=@mut n;
    update!(w);
    return n;
}
"#,
        false,
    );
    success(&result);
    let text = String::from_utf8_lossy(&result.stderr);
    assert_eq!(
        text.matches("Reference `s` is only read").count(),
        1,
        "{text}"
    );
    for unexpected in [
        "Reference `w`",
        "Variable `t`",
        "Variable `hidden`",
        "Parameter `lock`",
        "__macro_arg",
    ] {
        assert!(!text.contains(unexpected), "{text}");
    }
}

#[test]
fn macro_args_accepts_an_unconstrained_pack() {
    let (_, result) = compile(
        "import std::meta; macro func accept!(args:std::meta::Args) {} func main(){accept!(1,true);}",
        false,
    );
    success(&result);
}

#[test]
fn macro_pre_binds_a_plan_and_checks_its_bool_member() {
    let source = "export unit Plan {pub count:u64;pub valid:bool;} export const func parse(n:u64)->Plan{return Plan{n,n==2};}// main.mml\nimport std::meta; import provider; macro func count!(args:std::meta::Args)->u64 pre plan = provider::parse(args.count) check plan.valid {return plan.count;} func main()->i32{return cast<i32>(count!(1,true))-2;}";
    success(&compile(source, true).1);
    for (source, reason) in [
        (source.replace("1,true", "1"), "precondition returned false"),
        (
            source.replace("const func", "func"),
            "A const initializer must be a compile-time constant",
        ),
        (
            source.replace("check plan.valid", "check plan.count"),
            "check requires a bool condition",
        ),
    ] {
        let (_, result) = compile(&source, false);
        assert!(!result.status.success(), "{result:?}");
        assert!(
            String::from_utf8_lossy(&result.stderr).contains(reason),
            "{result:?}"
        );
    }
}

#[test]
fn macro_array_length_is_resolved_in_result_and_local_types() {
    let source = r#"
        import std::meta;
        macro func slots!(args: std::meta::Args) -> [u64:args.count] {
            const length = args.count;
            var result: [u64:length] = [u64:length]{};
            result[1] = 7;
            return result;
        }
        func main()->i32 { var result=slots!(1,2); return cast<i32>(result[1])-7; }
    "#;
    success(&compile(source, true).1);
}

#[test]
fn signed_decimal_handles_minimum_without_wraparound() {
    let (_, output) = compile(
        r#"import std;
func main()->i32 {
    var low:i64 = i64::min();
    std::println!("{} {} {}", -1, low, i64::max());
    return 0;
}"#,
        true,
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        text.contains("-1 -9223372036854775808 9223372036854775807"),
        "{text}"
    );
}

#[test]
fn homogeneous_pack_runs_in_order_and_accepts_typed_empty_pack() {
    let (_, output) = compile(
        r#"
import std::meta;
generic Integer(T) = std::meta::is_integer(T);
macro func<T:Integer> digits!(args:std::meta::Pack<T>)->T {
    var n:T=0;
    static for d in args { n=n*10+d; }
    return n;
}
macro func<T> count!(args:std::meta::Pack<T>)->u64 {return args.count;}
func main()->i32 {
    if(digits!(1,2,3)!=123 || digits!<i32>()!=0){return 1;}
    if(count!(true,false)!=2 || count!<bool>()!=0){return 2;}
    return 0;
}
"#,
        true,
    );
    success(&output);
}

#[test]
fn standard_pack_macros() {
    let (_, output) = compile(
        r#"
import std;
export unit Amount { pub n:i32; }
impl Amount {
    #[operator(Add)]#
    api func plus($self, other:$Amount)->Amount {return Amount{self->n+other->n};}
}
func<T:std::Arithmetic> double(x:T)->T {return x+x;}
func main()->i32 {
    var a = std::vec!(3, 5, 7);
    var b = std::vec!<i32>();
    b.push(9);
    if (a.len()!=3 || $a[1]!=5 || b.len()!=1 || $b[0]!=9) {return 1;}
    if (std::sum!(3, 5, 7)!=15 || std::sum!(42)!=42) {return 2;}
    if (std::sum!(1.5, 2.5)!=4.0) {return 3;}
    val total = std::sum!(Amount{2},Amount{3});
    if (double(total.n)!=10) {return 4;}
    var items = std::vec!(Amount{1},Amount{2});
    if (items.len()!=2) {return 5;}
    return 0;
}
"#,
        true,
    );
    success(&output);
}

#[test]
fn module_pack_macros_and_constraints() {
    let (_, result) = compile(
        r#"
import std::utils;
import std::collection::vec;
func<T:std::utils::Integer> id(x:T)->T{return x;}
func main()->i32 {
    var a = std::collection::vec::vec!(1, 2);
    return std::utils::sum!(id($a[0]), $a[1])-3;
}
"#,
        true,
    );
    success(&result);
}

#[test]
fn standard_pack_macros_reject_invalid_arguments() {
    for call in [
        "std::sum!()",
        "std::sum!(true,false)",
        "std::vec!(1,true)",
        "std::vec!()",
    ] {
        let (_, result) = compile(&format!("import std; func main() {{var x={call};}}"), false);
        let error = String::from_utf8_lossy(&result.stderr);
        assert!(
            !result.status.success() && error.contains("error:") && !error.contains("panicked"),
            "{call}: {error}"
        );
    }
}

#[test]
fn operator_constraint_dispatches_in_homogeneous_pack() {
    let (_, output) = compile(
        r#"
import std::meta;
generic Addable(T) = interface T { #[operator(Add)]# func add($self, other:$T)->T; }
unit Amount { pub n:i32; }
impl Amount {
    #[operator(Add)]#
    pub func plus($self, other:$Amount)->Amount {return Amount{self->n+other->n};}
}
macro func<T:Addable> sum!(initial:T, values:std::meta::Pack<T>)->T {
    var total=initial;
    static for value in values {total=total+value;}
    return total;
}
func main()->i32 {
    val result=sum!(Amount{1},Amount{2},Amount{3});
    return result.n-sum!(1,2,3);
}
"#,
        true,
    );
    success(&output);
}

#[test]
fn string_match_compares_contents() {
    let (_, result) = compile(
        r#"
func classify(text:str)->i32 {
    match(text) {
        "a" => {return 1;},
        "" => {return 2;},
        "中" => {return 3;},
        _ => {return 0;}
    }
}
func main()->i32 {
    val text:str="a";
    if(classify(text)!=1 || classify("")!=2 || classify("中")!=3 || classify("b")!=0){return 1;}
    return 0;
}
"#,
        true,
    );
    success(&result);
}

#[test]
fn size_is_available_as_field_and_method() {
    let (_, result) = compile(
        r#"
unit Packet {pub size:i32;}
unit Container {pub count:i32;}
impl Container {
    pub func size($self)->i32{return self->count;}
}
func main()->i32 {
    val p=Packet{7};
    val c=Container{7};
    return c.size()-p.size;
}
"#,
        true,
    );
    success(&result);
}

#[test]
fn floating_zero_division_matches_constant_evaluation() {
    let source = r#"
func divide(a:f64,b:f64)->f64{return a/b;}
func main()->i32 {
    const pos = 1.0 / 0.0;
    const neg = 1.0 / -0.0;
    const single:f32 = cast<f32>(1.0) / cast<f32>(0.0);
    if (pos <= 1.0 || neg >= -1.0 || single <= 1.0) {return 1;}
    if (divide(1.0,0.0) != pos || divide(-1.0,0.0) != neg) {return 2;}
    return 0;
}
"#;
    success(&compile(source, true).1);
}

#[test]
fn mixed_comparisons_promote_each_pair() {
    let source = r#"
func compare_values(a:i32,b:u64,c:f32,d:f64)->bool {
    return a < b && b > a && c <= d && d >= c && a != c && c == 1;
}
func main()->i32 {
    const less = cast<f32>(1.0) < 1.000000001;
    if (!less) {return 1;}
    var small:i8 = 100;
    var wide:i64 = 1000;
    if (small >= wide || 1000 <= small || small + 1 >= wide) {return 2;}
    var values = [1,2];
    var index:i32 = 2;
    if (index < small - 99 && values[index] == wide) {return 4;}
    if (wide >= 4294967296) {return 5;}
    if (!compare_values(-1,u64::max(),cast<f32>(1.0),1.000000001)) {return 3;}
    return 0;
}
"#;
    success(&compile(source, true).1);
}

#[test]
fn hash_map_result_does_not_borrow_the_lookup_key() {
    let (_, result) = compile(
        r#"
import std;
export unit Key {pub id:$i32;}
impl Key {
    api func hash($self)->u64{return 7;}
    #[operator(Eq)]#
    api func equals($self,other:$Key)->bool{return $(self->id)==$(other->id);}
}
func main()->i32{
    val stored=1;
    var query=1;
    var map=std::HashMap<Key,i32>::new();
    map.insert(Key{@stored},42);
    val item=map.get(Key{@query});
    query=2;
    if $item.unwrap()!=42{return 1;}
    query=1;
    val writable=map.get_mut(Key{@query});
    query=3;
    $writable.unwrap()+=1;
    return $map.get(Key{@stored}).unwrap()-43;
}
"#,
        true,
    );
    success(&result);
}

#[test]
fn hash_map_collision_and_growth() {
    let source = r#"
import std;
export unit Key { pub id:i32; }
impl Key {
    api func hash($self)->u64 {return 7;}
}
func<K:std::Hashable> fingerprint(key:K)->u64 {return key.hash();}
impl Key {
    #[operator(Eq)]#
    api func equals($self,other:$Key)->bool {return self->id==other->id;}
}
func read(item:std::Option<$i32>)->i32 {
    match (p = @item) {
        $i32 => {return $$p;},
        std::None => {return -1;}
    }
}
func main()->i32 {
    var m = std::hash_map!(std::Pair<i32,i32>{1,2}, std::Pair<i32,i32>{9,3});
    if (read(m.get(9))!=3 || read(m.get(17))!=-1) {return 1;}
    var i:i32 = 0;
    while (i<100) {
        m.insert(i,i+1);
        i+=1;
    }
    if (m.len()!=100 || read(m.get(9))!=10 || !m.contains_key(99)) {return 2;}
    if (fingerprint(Key{0})!=7) {return 7;}
    var collisions = std::hash_map!(std::Pair<Key,i32>{Key{1},11},std::Pair<Key,i32>{Key{2},22});
    collisions.insert(Key{1},33);
    if (collisions.len()!=2 || read(collisions.get(Key{2}))!=22) {return 3;}
    $collisions.get_mut(Key{1}).unwrap() += 1;
    if (read(collisions.get(Key{1}))!=34) {return 4;}
    var words = std::HashMap<std::String,i32>::new();
    words.insert(std::String::from("hello"),5);
    if (read(words.get(std::String::from("hello")))!=5) {return 5;}
    var labels = std::hash_map!({1,"first"}, {1,"last"});
    var typed = std::hash_map!<i64,str>({1,"one"}, std::Pair{2,"two"});
    var inferred = std::hash_map!(std::Pair{1,"hello"});
    if (typed.len()!=2 || inferred.len()!=1 || !str::eq($typed.get(2).unwrap(),"two")) {return 8;}
    val standalone = std::Pair{42,"answer"};
    if (standalone.key!=42 || !str::eq(standalone.value,"answer")) {return 9;}
    if (labels.len()!=1 || !str::eq($labels.get(1).unwrap(),"last")) {return 6;}
    var other = std::hash_map!<i32,i32>();
    return cast<i32>(other.len());
}
"#;
    success(&compile(source, true).1);
}

#[test]
fn hash_map_rejects_keys_missing_equality_or_hash() {
    for (method, missing) in [
        ("impl Key { api func hash($self)->u64{return 1;} }", "operator<Eq>"),
        (
            "impl Key { #[operator(Eq)]# api func equals($self, other:$Key)->bool{return true;} }",
            "hash",
        ),
    ] {
        let source = format!(
            "import std; export unit Key {{pub n:i32;}} {method}
             func main()->i32{{var m=std::HashMap<Key,i32>::new();return 0;}}"
        );
        let (_, output) = compile(&source, false);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains(missing),
            "{error}"
        );
    }
}

#[test]
fn hash_map_inference_rejects_incomplete_or_conflicting_types() {
    for expr in [
        "std::hash_map!()",
        "std::hash_map!({1,2},{2,true})",
        "std::hash_map!({1,2},{true,3})",
        "std::hash_map!<i32,str>({1,2})",
        "std::hash_map!({1})",
        "Private{1}",
    ] {
        let source = format!(
            "import std; unit<T> Private {{field:T;}}
             func main()->i32{{var value={expr};return 0;}}"
        );
        let (_, output) = compile(&source, false);
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !output.status.success() && error.contains("error:") && !error.contains("Syntax error"),
            "{expr}: {error}"
        );
    }
}

#[test]
fn shared_owners() {
    let source = r#"
import std;
func main()->i32 {
    var a = std::Rc<i32>::new(42);
    anonymous {
        var b = a.clone();
        if (a.strong_count()!=2 || $b.get()!=42) {return 1;}
    }
    if (a.strong_count()!=1) {return 2;}
    var c = std::Arc<i32>::new(73);
    anonymous {
        var d = c.clone();
        if (c.strong_count()!=2 || $d.get()!=73) {return 3;}
    }
    if (c.strong_count()!=1) {return 4;}
    return 0;
}
"#;
    success(&compile(source, true).1);
}

#[test]
fn shared_owners_drop_payload_once() {
    let source = r#"
import std;
import c_std::io;
resource Token:i32 {null=-1; deconstruct=finish(self);}
#[unsafe]# func finish(n:i32){ c_std::io::putchar(n); }
unit Payload {pub token:res<Token>;}
#[unsafe]# func main()->i32 {
    anonymous {
        var k:res<Token> = 65;
        var a = std::Rc<Payload>::new(Payload{k});
        anonymous {
            var b = a.clone();
            var moved = b;
            if(moved.strong_count()!=2){return 1;}
        }
        c_std::io::putchar(49);
    }
    anonymous {
        var k:res<Token> = 66;
        var a = std::Arc<Payload>::new(Payload{k});
        var b = a.clone();
        c_std::io::putchar(50);
    }
    return 0;
}
"#;
    let (_, out) = compile(source, true);
    success(&out);
    assert!(out.stdout.ends_with(b"1A2B"), "{out:?}");
}

#[test]
fn shared_owners_across_workers() {
    let source = r#"
import std;
import std::thread;
func read(x:std::Arc<i32>)->i32 {
    val b=x.clone();
    return $b.get();
}
func main()->i32 {
    var a=std::Arc<i32>::new(21);
    var t=std::thread::spawn(function_get(read),a.clone());
    var u=std::thread::spawn(function_get(read),a.clone());
    val n=t.join()+u.join();
    if (a.strong_count()!=1) { return 1; }
    return n-42;
}
"#;
    success(&compile(source, true).1);
}

#[test]
fn shared_owners_reject_rc_thread_transfer() {
    for (ty, arg) in [
        ("std::Rc<i32>", "a.clone()"),
        ("$std::Rc<i32>", "@a"),
        ("Nested", "Nested{a.clone()}"),
        (
            "std::Arc<std::Rc<i32>>",
            "std::Arc<std::Rc<i32>>::new(a.clone())",
        ),
    ] {
        let source = format!(
            r#"
import std;
import std::thread;
unit Nested {{ pub inner: std::Rc<i32>; }}
func read(x:{ty})->i32 {{return 0;}}
func main()->i32 {{
    var a=std::Rc<i32>::new(42);
    var t=std::thread::spawn(function_get(read),{arg});
    return t.join();
}}
"#
        );
        let (_, out) = compile(&source, false);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(
            !out.status.success() && err.contains("thread-local type"),
            "{ty}: {err}"
        );
    }
}

#[test]
fn shared_owners_nested_and_reassigned() {
    let source = r#"
import std;
func main()->i32{
    var owner=std::Arc<std::String>::new(std::String::from("hello"));
    var second=owner.clone();
    second=std::Arc<std::String>::new(std::String::from("ok"));
    if(owner.strong_count()!=1 || second.get()->len()!=2){return 1;}
    var v=std::Vec<std::Arc<std::String>>::new();
    v.push(owner.clone());
    v.push(owner.clone());
    if(owner.strong_count()!=3 || owner.get()->len()!=5){return 2;}
    return 0;
}
"#;
    success(&compile(source, true).1);
}

#[test]
fn meta_using_aliases() {
    let (_, out) = compile(
        "import std::meta; export using A = std::meta::Args;\n// main.mml\nimport provider; using X = provider::A; macro func f!(args:X){} func main(){f!(1,true);}",
        false,
    );
    success(&out);
    let (_, out) = compile(
        "import std::meta; using _ = {std::meta::Args,std::meta::Pack,std::meta::members_of} macro func f!(args:Pack<i32>){} func main(){f!(1,2);}",
        false,
    );
    success(&out);
    let (_, out) = compile("using _ = std::meta::Args; func main(){}", false);
    assert!(!out.status.success());
}

#[test]
fn infer_associated_owner_through_using() {
    let (_, output) = compile(
        r#"import std;
export using Handle = std::Rc;
export unit<T> Boxed { pub item:T; }
impl Boxed<T> {
    export func make(x:T)->Boxed<T> { return Boxed{x}; }
}
export using Container = Boxed;
// main.mml
import provider;
import std;
using _ = std::Rc;
using Local = provider::Container;
using Again = Local;
func main()->i32 {
    val a = std::Rc::new(10);
    val b = Rc::new(11);
    val c = provider::Handle::new(12);
    val d = Again::make(13);
    val e = provider::Container::make(14);
    return d.item + e.item - 27;
}"#,
        true,
    );
    success(&output);
}

#[test]
fn shared_owners_dynamic_borrows() {
    for kind in ["Rc", "Arc"] {
        let source = r#"
import std;
func main()->i32 {
    val a=std::Rc::new(12);
    a.get_mut();
    a.try_get();
    if a.strong_count()!=1 {return 7;}
    val b=a.clone();
    anonymous {
        val first=a.get();
        val second=b.try_get().unwrap();
        match x=b.try_get_mut() {
            std::None => {},
            _ => {return 1;}
        }
        if $first + $second != 24 {return 2;}
    }
    anonymous {
        var write=b.get_mut();
        match y=a.try_get() {
            std::None => {},
            _ => {return 3;}
        }
        match z=b.try_get_mut() {
            std::None => {},
            _ => {return 4;}
        }
        $write+=30;
    }
    anonymous {
        val again=a.try_get_mut().unwrap();
        if $again != 42 {return 5;}
    }
    if a.strong_count()!=2 {return 6;}
    return $b.get()-42;
}
"#
        .replace("std::Rc", &format!("std::{kind}"));
        success(&compile(&source, true).1);
        success(&compile_with_flags(&source, true, &["--release"]).1);
    }
}

#[test]
fn shared_owners_arc_exclusion_across_workers() {
    let source = r#"
import std;
import std::thread;
func probe(x:std::Arc<i32>)->i32 {
    match a=x.try_get() {
        std::None => {},
        _ => {return 1;}
    }
    match b=x.try_get_mut() {
        std::None => {return 0;},
        _ => {return 2;}
    }
}
func main()->i32 {
    val x=std::Arc::new(0);
    anonymous {
        var writer=x.get_mut();
        var t=std::thread::spawn(function_get(probe),x.clone());
        if t.join()!=0 {return 1;}
        $writer=42;
    }
    if $x.get()!=42 || $x.get()!=42 {return 2;}
    return $x.get_mut()-42;
}
"#;
    success(&compile(source, true).1);
}

#[test]
fn shared_owners_conflicts_abort() {
    for (kind, method) in [("Rc", "get_mut"), ("Arc", "get")] {
        let source = format!(
            r#"
import std;
func main()->i32 {{
    val x=std::{kind}::new(42);
    val held=x.get_mut();
    val conflict=x.{method}();
    return $held-$conflict;
}}
"#
        );
        let (root, out) = compile(&source, true);
        assert!(
            root.path().join("build/default/main.exe").is_file() && !out.status.success(),
            "{out:?}"
        );
    }
}

#[test]
fn shared_owners_example() {
    let source = include_str!("../crates/examples/sources/shared_owners.mml");
    let (_, output) = compile(source, true);
    success(&output);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("local owners=2") && stdout.contains("sum=42 owners=1"),
        "{stdout}"
    );
}

#[test]
fn shared_owners_guard_references_cannot_escape() {
    for kind in ["Rc", "Arc"] {
        let source = format!(
            r#"
import std;
func bad(x:$std::{kind}<i32>)->$mut i32 {{
    var held=x->get_mut();
    return @mut $held;
}}
func main()->i32 {{
    val x=std::{kind}::new(0);
    return $bad(@x);
}}
"#
        );
        let (_, output) = compile(&source, false);
        assert!(
            !output.status.success()
                && String::from_utf8_lossy(&output.stderr).contains("outlives this function"),
            "{output:?}"
        );
    }
}

#[test]
fn async_file_read() {
    let (_, result) = compile(include_str!("../crates/examples/sources/async_read.mml"), true);
    success(&result);
    assert!(String::from_utf8_lossy(&result.stdout).contains("42 ready"));
    let diagnostics = String::from_utf8_lossy(&result.stderr);
    for call in ["c_std::runtime::fwrite(", "c_std::io::fclose("] {
        assert!(!diagnostics.contains(call), "{diagnostics}");
    }
}

#[test]
fn async_file_read_requires_join() {
    let (_, out) = compile(
        "import std::fs; func main()->i32{var task=std::fs::read_async(\"missing\");return 0;}",
        false,
    );
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && err.contains("must be unlocked"), "{err}");
}

#[test]
fn async_file_read_handles_empty_binary_and_missing_files() {
    let (_, result) = compile(
        r#"
import std::fs;
import std::base;
import std::utils;
func main() -> i32 {
    std::fs::write("empty", "").unwrap();
    var bytes = std::base::String::new();
    var i:u64 = 0;
    while i < 131073 {
        bytes.push_byte(cast<i8>(i % 127));
        i += 1;
    }
    std::fs::write("data", bytes.view()).unwrap();
    var first = std::fs::read_async("empty");
    var second = std::fs::read_async("data");
    val content = second.join().unwrap();
    val empty = first.join().unwrap();
    std::fs::remove_file("empty").unwrap();
    std::fs::remove_file("data").unwrap();
    if empty.len() != 0 || !str::eq(content.view(), bytes.view()) { return 1; }
    var missing = std::fs::read_async("data");
    val result = missing.join();
    if val failure:std::utils::Failure<std::fs::Error> = result {
        if failure.error == std::fs::Error::Open { return 0; }
    }
    return 2;
}
"#,
        true,
    );
    success(&result);
}

#[test]
fn container_format() {
    let (_, output) = compile(include_str!("std_cases/container_format.mml"), true);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.lines().collect::<Vec<_>>().ends_with(&[
            "[5] [6] {7} None Failure(8) [[9, 10]]",
            "1 [[9, 10]]",
            "[1, 2] [] {1: 2} Some(3) Success(4)",
        ]),
        "{stdout}"
    );
}

#[test]
fn macro_inline_preserves_places_and_evaluates_calls_once() {
    let (_, output) = compile(
        r#"
import std;
import std::meta;
macro func length!(xs: std::Vec<i32>) -> u64 {
    val __macro_arg_0 = xs.len();
    val output = __macro_arg_0;
    if output > 0 { return output; }
    return 99;
}
func make(n: $mut i32) -> std::Vec<i32> {
    $n = $n + 1;
    return std::vec!(1, 2);
}
macro func twice!(xs: std::Vec<i32>) -> u64 {
    return xs.len() + xs.len();
}
func main() {
    var n = 0;
    val output = std::vec!(1, 2, 3);
    val __mlc__macro = length!(output);
    val size = length!(output) + __mlc__macro;
    val x = twice!(make(@mut n));
    std::println!("{} {} {} {} {}", output, output, size, x, n);
}
"#,
        true,
    );
    success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).lines().last(),
        Some("[1, 2, 3] [1, 2, 3] 6 4 1")
    );
}

#[test]
fn macro_inline_consumption_moves_the_original_place() {
    let (_, output) = compile(
        r#"
import std;
import std::meta;
macro func take!(xs: std::Vec<i32>) -> std::Vec<i32> { return xs; }
func main() {
    val xs = std::vec!(1, 2);
    val ys = take!(xs);
    std::println!("{} {}", ys, xs);
}
"#,
        false,
    );
    let err = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && err.contains("moved value"),
        "{err}"
    );
}

#[test]
fn macro_inline_projects_owned_elements_and_exits_inner_loops() {
    let (_, output) = compile(
        r#"
import std;
import std::meta;
unit Holder { pub xs: std::Vec<i32>; }
func next(i: $mut i32) -> i32 {
    $i = $i + 1;
    return 0;
}
macro func size!(xs: std::Vec<i32>) -> u64 {
    var i = 1;
    while i > 0 {
        if xs.len() > 0 { return xs.len(); }
        i = i - 1;
    }
    return 0;
}
func main() {
    var n = 0;
    val data: [Holder:1] = [Holder {std::vec!(7, 8)}];
    val size = size!(data[next(@mut n)].xs);
    std::println!("{} {} {}", data[0].xs, size, n);
}
"#,
        true,
    );
    success(&output);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout).lines().last(),
        Some("[7, 8] 2 1")
    );
}

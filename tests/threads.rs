mod support;
use std::{fs, process::Command};

fn check(source: &str, error: Option<&str>) {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = LOCK.lock().unwrap();
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("main.mml"), source).unwrap();
    fs::write(dir.path().join("config.toml"), "").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(dir.path())
        .env("MLC", support::library())
        .args([
            if error.is_some() { "build" } else { "run" },
            "main.mml",
            "--config",
            "config.toml",
        ])
        .output()
        .unwrap();
    if let Some(message) = error {
        assert!(
            !out.status.success() && String::from_utf8_lossy(&out.stderr).contains(message),
            "{source}\n{out:?}"
        );
    } else {
        assert!(out.status.success(), "{source}\n{out:?}");
    }
}
#[test]
fn atomic_method_names_do_not_override_user_implementations() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("std")).unwrap();
    fs::write(
        dir.path().join("std/atomic.mml"),
        r#"
        export enum Order { Relaxed }
        #[atomic]# export unit<T> AtomicNumeric { value:T; }
        impl AtomicNumeric<T> {
            api func new(v:T)->AtomicNumeric<T>{return AtomicNumeric<T>{v};}
            api func load($self,order:Order)->T{return cast<T>(42);}
        }
    "#,
    )
    .unwrap();
    fs::write(
        dir.path().join("main.mml"),
        r#"
        import std::atomic;
        func main()->i32 {
            val x=std::atomic::AtomicNumeric<i32>::new(2);
            return x.load(std::atomic::Order::Relaxed)-42;
        }
    "#,
    )
    .unwrap();
    fs::write(dir.path().join("config.toml"), "").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(dir.path())
        .env("MLC", support::library())
        .args(["run", "main.mml", "--config", "config.toml"])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}

#[test]
fn user_methods_specialize_on_constant_arguments() {
    check(
        r#"
        enum Mode { First, Second }
        unit Example {}
        impl Example {
            pub func<const mode:Mode> pick($self)->i32 {
                if (mode.value()==Mode::First.value()) {return 7;}
                return 9;
            }
        }
        func main()->i32 {
            val x=Example{};
            val p=@x;
            return x.pick<Mode::First>()+p->pick<Mode::Second>()-16;
        }
    "#,
        None,
    );
}

#[test]
fn atomic_intrinsics_work_without_the_wrapper() {
    check(
        r#"
        import std::atomic::intrinsics;
        using Order = std::atomic::intrinsics::Order;
        #[atomic]# unit Counter { value: i32; }
        impl Counter {
            pub func new() -> Counter { return Counter{1}; }
        }
        func main() -> i32 {
            val x = Counter::new();
            std::atomic::intrinsics::store(@x, 5, Order::Release);
            return std::atomic::intrinsics::load(@x, Order::Acquire) - 5;
        }
    "#,
        None,
    );
}

#[test]
fn shared_atomic_counter() {
    check(include_str!("../crates/examples/sources/threads.mml"), None);
}
#[test]
fn atomic_operations_return_previous_value() {
    check(
        r#"
import std::atomic;
using Order = std::atomic::Order;
func main()->i32 {
    val x=std::atomic::AtomicNumeric<u64>::new(2);
    const release=Order::Release;
    x.store<release>(4);
    if(x.swap<Order::AcqRel>(7)!=4){return 1;}
    if(x.compare_exchange<Order::Acquire,Order::Relaxed>(8,9)!=7 || x.load<Order::Acquire>()!=7){return 2;}
    if(x.compare_exchange<Order::SeqCst,Order::SeqCst>(7,9)!=7 || x.fetch_sub<Order::Relaxed>(1)!=9){return 3;}
    if(std::atomic::load(@x,std::atomic::Order::Acquire)!=8){return 4;}
    return 0;
}"#,
        None,
    );
}
#[test]
fn thread_contracts() {
    let prefix = r#"import std::thread;
func work(x:$mut i32)->i32{$x+=1;return $x;}
func flag()->bool{return true;}
func main()->i32{
    var a=41;
    var t=std::thread::spawn(function_get(work),@mut a);
"#;
    for (body, message) in [
        ("return 0;", "must be unlocked"),
        ("if(flag()){t.abort();}return 0;", "must be unlocked"),
        (
            "if(flag()){t.abort();}t.join();return 0;",
            "definitely locked",
        ),
        ("t.join();t.abort();return 0;", "definitely locked"),
        ("var u=t;u.join();return 0;", "locked async result"),
        ("a=5;t.abort();return 0;", "live borrow"),
        ("val n=a;t.abort();return n;", "live borrow"),
        (
            "t=std::thread::spawn(function_get(work),@mut a);t.abort();return 0;",
            "locked async result",
        ),
    ] {
        check(&format!("{prefix}{body}}}"), Some(message));
    }
    check(
        &format!("{prefix}if(flag()){{t.join();}}else{{t.abort();}}return a-42;}}"),
        None,
    );
    check(
        &format!(
            "{}$p=1;t.abort();return 0;}}",
            prefix
                .replace("var t=", "val p=@mut a;var t=")
                .replace(",@mut a", ",p")
        ),
        Some("live borrow"),
    );
}
#[test]
fn cancellation_and_result_lifetime() {
    check(
        r#"import std::thread;
func worker(x:$mut i32)->i32{
    var i=0;
    while(i<10000000){
        if(std::thread::cancelled()){$x=42;return 0;}
        i+=1;
    }
    return 1;
}
func main()->i32{
    var x=1;
    var task=std::thread::spawn(function_get(worker),@mut x);
    task.abort();
    if(std::thread::cancelled()){return 2;}
    return x-42;
}"#,
        None,
    );
    check(
        r#"import std::thread;
func worker(x:$i32)->$i32{return x;}
func main()->i32{
    var x=1;
    var task=std::thread::spawn(function_get(worker),@x);
    val r=task.join();
    x=2;
    return $r;
}"#,
        Some("live borrow"),
    );
}
#[test]
fn contract_is_independent_of_thread_names() {
    let src = r#"
#[async]#
unit Job{pub id:i32;}
impl Job {
    #[unlock]#
    pub func finish($mut self){}
}
func begin(input:$mut i32)->Job{return Job{1};}
func main()->i32{var a=0;var j=begin(@mut a);j.finish();a=2;return a-2;}
"#;
    check(src, None);
    check(
        &src.replace("j.finish();a=2;", "a=2;j.finish();"),
        Some("live borrow"),
    );
    check(
        &src.replace("var j=begin(@mut a);j.finish();", "begin(@mut a);"),
        Some("Bind the async result"),
    );
    check(
        &src.replace(
            "var j=begin(@mut a);j.finish();",
            "while(true){var j=begin(@mut a);break;}",
        ),
        Some("must be unlocked"),
    );
    check(
        "#[unlock]# func bad(){}func main(){}",
        Some("unlock method"),
    );
    check(&src.replace("#[async]#", "#[async,atomic]#"), None);
}

#[test]
fn atomic_members_follow_ordinary_visibility_and_access_rules() {
    check(
        "#[atomic]# unit Secret{n:i32;}func read(x:$Secret)->i32{return x->n;}func main(){}",
        Some("Invalid member access"),
    );
    check(
        r#"
        #[atomic]# unit Empty {}
        #[atomic]# union Choice = i32 | str;
        #[atomic]# unit<const N:u64> Buffer { pub data:[i32:N]; }
        #[atomic]# unit<T> Pair { pub label:T; value:i32; }
        impl Pair<T> {
            pub func set($mut self, n:i32) { self->value=n; }
            pub func read($self)->i32 { return self->value; }
            pub func new(label:T)->Pair<T> {return Pair<T>{label,0};}
        }
        func main()->i32 {
            var pair=Pair<f64>::new(1.0);
            pair.label=2.0;
            var buffer=Buffer<2>{[20,22]};
            pair.set(buffer.data[0]+buffer.data[1]);
            if(pair.label!=2.0){return 1;}
            return pair.read()-42;
        }
    "#,
        None,
    );
}

#[test]
fn atomic_storage_is_checked_only_by_integer_intrinsics() {
    check(
        r#"
        import std::atomic;
        #[atomic]# unit Counter { pub n:i32; pub other:i32; }
        func main()->i32 {
            var x=Counter{4,7};
            x.n=5;
            std::atomic::store(@x, 42, std::atomic::Order::Release);
            if(x.other!=7){return 1;}
            return std::atomic::load(@x,std::atomic::Order::Acquire)-42;
        }
    "#,
        None,
    );
    for declaration in ["unit X {}", "unit X {pub n:f32;}", "union X = i32 | str;"] {
        check(
            &format!(
                "import std::atomic; #[atomic]# {declaration} func read(x:$X){{std::atomic::load(x,std::atomic::Order::Acquire);}} func main(){{}}"
            ),
            Some("Atomic operations require"),
        );
    }
}

#[test]
fn scalar_is_not_an_atomic_reference() {
    check(
        "import std::atomic;func main(){std::atomic::load(1,std::atomic::Order::Acquire);}",
        Some("Invalid argument or target type for builtin"),
    );
}

#[test]
fn worker_transfers_owned_result() {
    check(
        r#"import std;
import std::thread;
func work(x:i32)->std::String{return std::String::from("hello");}
func main()->i32{
 var t=std::thread::spawn(function_get(work),2);
 val s=t.join();
 if(s.len()!=5){return 1;}
 return 0;
}
"#,
        None,
    );
}

#[test]
fn atomic_snapshot_requires_load_while_shared() {
    let demo = include_str!("../crates/examples/sources/threads.mml");
    check(
        &demo.replace("val expected =", "val snapshot = counter; val expected ="),
        Some("live borrow"),
    );
    check(
        &demo.replace(
            "val expected =",
            "val snapshot = counter.load<Order::Acquire>(); val expected =",
        ),
        None,
    );
}

#[test]
fn invalid_atomic_orders_are_rejected_at_the_call_site() {
    for (call, message) in [
        ("x.load<Order::Release>()", "Invalid atomic order"),
        ("x.store<Order::AcqRel>(1)", "Invalid atomic order"),
        (
            "x.compare_exchange<Order::Release,Order::Acquire>(1,2)",
            "Invalid compare_exchange failure order",
        ),
        (
            "x.compare_exchange<Order::SeqCst,Order::Release>(1,2)",
            "Invalid compare_exchange failure order",
        ),
        (
            "std::atomic::load(@x,Order::AcqRel)",
            "Invalid atomic order",
        ),
        ("x.load<0>()", "Type mismatch"),
        ("var o=Order::Acquire;x.load<o>()", "known at compile time"),
        ("x.load()", "Generic argument count"),
    ] {
        let source = format!(
            "import std::atomic;using Order=std::atomic::Order;func main()->i32{{val x=std::atomic::AtomicNumeric<i32>::new(0);{call};return 0;}}"
        );
        check(&source, Some(message));
    }
}

#[test]
fn thread_api_follows_target_even_with_a_shared_parse_cache() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("config.toml"), "").unwrap();
    fs::write(
        dir.path().join("main.mml"),
        r#"
import std::thread;
import std::mutex;
#[os(none)]# import missing::embedded_only;
#[os(windows)]# func work(x:i32)->i32{return x+1;}
#[os(linux,macos)]# func work(x:i32)->i32{return x+2;}
func main()->i32{
    val m=std::mutex::Mutex<i32>::new(1);
    val held=m.get();
    var t=std::thread::spawn(function_get(work),$held.get_ref());
    return t.join();
}
"#,
    )
    .unwrap();
    for target in [
        "x86_64-pc-windows-msvc",
        "x86_64-pc-windows-gnu",
        "aarch64-pc-windows-msvc",
        "aarch64-pc-windows-gnu",
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        "x86_64-unknown-linux-musl",
        "aarch64-unknown-linux-musl",
        "x86_64-apple-darwin",
        "aarch64-apple-darwin",
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(dir.path())
            .env("MLC", support::library())
            .args([
                "ll",
                "main.mml",
                "--config",
                "config.toml",
                "--triplet",
                target,
            ])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{target}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let ir = fs::read_to_string(
            dir.path()
                .join("build/ll/debug")
                .join(target)
                .join("std/thread.ll"),
        )
        .unwrap();
        let mutex = fs::read_to_string(
            dir.path()
                .join("build/ll/debug")
                .join(target)
                .join("std/mutex.ll"),
        )
        .unwrap();
        assert_eq!(
            mutex.contains("AcquireSRWLockExclusive"),
            target.contains("windows"),
            "{target}"
        );
        assert_eq!(
            mutex.contains("pthread_mutex_lock"),
            !target.contains("windows"),
            "{target}"
        );
        for symbol in [
            "TlsSetValue",
            "TlsGetValue",
            "CreateThread",
            "WaitForSingleObject",
            "CloseHandle",
        ] {
            assert_eq!(
                ir.contains(symbol),
                target.contains("windows"),
                "{target}: {symbol}"
            );
        }
        for symbol in [
            "pthread_setspecific",
            "pthread_getspecific",
            "pthread_create",
            "pthread_join",
        ] {
            assert_eq!(
                ir.contains(symbol),
                !target.contains("windows"),
                "{target}: {symbol}"
            );
        }
    }
}

#[test]
fn async_transfer_checks_arguments_and_result_without_thread_builtins() {
    let declarations = r#"
resource Local:i32 { null=-1; no_send=true; deconstruct=close(self); }
func close(id:i32) {}
#[async]#
unit Job { pub id:i32; }
impl Job {
    #[unlock]#
    pub func finish($mut self){}
}
"#;
    for body in [
        "func begin(x:res<Local>)->Job{return Job{1};}
         func main(){var x:res<Local> =1;var j=begin(x);j.finish();}",
        "func begin(x:res<Local>)->Job{return Job{1};}
         func main(){var x:res<Local> =1;var j=function_call(function_get(begin),x);j.finish();}",
        "impl Job { pub func begin(x:res<Local>)->Job{return Job{1};} }
         func main(){var x:res<Local> =1;var j=Job::begin(x);j.finish();}",
        "#[async]# unit Task { pub x:res<Local>; }
         impl Task {
             #[unlock]# pub func finish($mut self){}
         }
         func begin()->Task{var x:res<Local> =1;return Task{x};}
         func main(){var j=begin();j.finish();}",
    ] {
        check(&format!("{declarations}{body}"), Some("thread-local type"));
    }
}

#[test]
fn resource_policy_controls_thread_transfer() {
    for (flag, error) in [
        ("no_send=true;", Some("thread-local type")),
        ("no_send=false;", None),
        ("", None),
    ] {
        let source = format!(
            r#"
import std::thread;
resource Handle:i32 {{
    null=-1;
    {flag}
    deconstruct=close(self);
}}
func close(id:i32) {{}}
unit Packet {{ pub handle:res<Handle>; }}
func work(input:Packet)->i32 {{return 0;}}
func main()->i32 {{
    var handle:res<Handle> = 1;
    var t=std::thread::spawn(function_get(work),Packet{{handle}});
    return t.join();
}}
"#
        );
        check(&source, error);
    }
}

#[test]
fn mutex_guards_unlock_after_move_and_scope_exit() {
    check(
        r#"
import std;
func change(m:$std::Mutex<i32>){
    var first=m->get();
    var held=first;
    $held.get_mut()+=1;
    return;
}
func main()->i32{
    val m=std::Mutex<i32>::new(41);
    change(@m);
    val held=m.get();
    return $held.get_ref()-42;
}
"#,
        None,
    );
}
#[test]
fn mutex_workers_share_data() {
    check(
        r#"
import std;
import std::thread;
func work(m:$std::Mutex<i32>)->i32 {
    var i=0;
    while(i<10000){
        var held=m->get();
        $held.get_mut()+=1;
        i+=1;
    }
    return 0;
}
func main()->i32{
    val m=std::Mutex<i32>::new(0);
    var a=std::thread::spawn(function_get(work),@m);
    var b=std::thread::spawn(function_get(work),@m);
    a.join();
    b.join();
    val held=m.get();
    return $held.get_ref()-20000;
}
"#,
        None,
    );
}
#[test]
fn mutex_guard_is_thread_local() {
    check(
        r#"
import std;
import std::thread;
func work(g:std::MutexRef<i32>)->i32{return $g.get_ref();}
func main()->i32{
    val m=std::Mutex<i32>::new(0);
    var t=std::thread::spawn(function_get(work),m.get());
    return t.join();
}
"#,
        Some("thread-local type"),
    );
}
#[test]
fn shared_mutex_reference_cannot_escape() {
    check(
        r#"
import std;
func bad(m:$std::Mutex<i32>)->$i32{
    val g=m->get();
    return g.get_ref();
}
func main()->i32{
    val m=std::Mutex<i32>::new(0);
    return $bad(@m);
}
"#,
        Some("outlives this function"),
    );
}
#[test]
fn mutex_reference_cannot_escape() {
    check(
        r#"
import std;
func bad(m:$std::Mutex<i32>)->$mut i32{
    var g=m->get();
    return g.get_mut();
}
func main()->i32{
    val m=std::Mutex<i32>::new(0);
    return $bad(@m);
}
"#,
        Some("outlives this function"),
    );
}

#[test]
fn deref_and_arrow_follow_guard_access() {
    check(
        r#"
import std;
unit Point { pub x:i32; }
impl Point {
    pub func bump($mut self) { self->x += 1; }
    pub func read($self)->i32 { return self->x; }
}
func main()->i32 {
    val rc=std::Rc::new(Point{10});
    val arc=std::Arc::new(20);
    val lock=std::Mutex::new(Point{0});
    var g=lock.get();
    g->x=rc.get()->read();
    g->bump();
    g->x+=$arc.get();
    val n=std::Mutex::new(4);
    var held=n.get();
    $held+=1;
    return g->read()+$held-36;
}
"#,
        None,
    );
}

#[test]
fn deref_cannot_escape_guard() {
    check(
        r#"
import std;
func bad(m:$std::Mutex<i32>)->$mut i32{
    var g=m->get();
    return @mut $g;
}
func main()->i32{
    val m=std::Mutex<i32>::new(0);
    return $bad(@m);
}
"#,
        Some("outlives this function"),
    );
}

#[test]
fn variadic_worker_inputs() {
    let source = r#"import std::thread;
func add(a:i32,b:bool,out:$mut i32)->i32{if b {$out+=a;} return $out;}
func main()->i32{
    var n=2;
    var s=std::thread::spawn(function_get(add),40,true,@mut n);
    return s.join()-42;
}"#;
    check(source, None);
    check(
        &source.replace("return s.join()", "n=0; return s.join()"),
        Some("live borrow"),
    );
}

#[test]
fn worker_arity_and_capture_order() {
    let source = r#"import std::thread;
func empty()->i32{return 20;}
func while_loop(start:i32,end:i32)->i32{return end-start;}
func main()->i32{
    var a=std::thread::spawn(function_get(empty));
    var b=std::thread::spawn(function_get(while_loop),10,30);
    return a.join()-b.join();
}"#;
    check(source, None);
    check(&source.replace(",10,30", ",10"), Some("Argument count"));
    check(
        &source.replace(",10,30", ",10,30,40"),
        Some("Argument count"),
    );
    check(&source.replace(",10,30", ",10,true"), Some("Type mismatch"));
}

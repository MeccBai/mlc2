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
    x.store(4,release);
    if(x.swap(7,Order::AcqRel)!=4){return 1;}
    if(x.compare_exchange(8,9,Order::Acquire,Order::Relaxed)!=7 || x.load(Order::Acquire)!=7){return 2;}
    if(x.compare_exchange(7,9,Order::SeqCst,Order::SeqCst)!=7 || x.fetch_sub(1,Order::Relaxed)!=9){return 3;}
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
unit Job{pub id:i32;};
#[unlock]#
pub Job::func finish(mut self){}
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
    check(
        "#[atomic]# unit Bad{pub x:i32;};func main(){}",
        Some("atomic unit"),
    );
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
            "val snapshot = counter.load(Order::Acquire); val expected =",
        ),
        None,
    );
}

#[test]
fn invalid_atomic_orders_are_rejected_at_the_call_site() {
    for (call, message) in [
        ("x.load(Order::Release)", "Invalid atomic order"),
        ("x.store(1,Order::AcqRel)", "Invalid atomic order"),
        (
            "x.compare_exchange(1,2,Order::Release,Order::Acquire)",
            "Invalid compare_exchange failure order",
        ),
        (
            "x.compare_exchange(1,2,Order::SeqCst,Order::Release)",
            "Invalid compare_exchange failure order",
        ),
        (
            "std::atomic::load(@x,Order::AcqRel)",
            "Invalid atomic order",
        ),
        ("x.load(0)", "compile-time constant"),
        ("var o=Order::Acquire;x.load(o)", "compile-time constant"),
        ("x.load()", "Argument count"),
    ] {
        let source = format!(
            "import std::atomic;using Order=std::atomic::Order;func main()->i32{{val x=std::atomic::AtomicNumeric<i32>::new(0);{call};return 0;}}"
        );
        check(&source, Some(message));
    }
}

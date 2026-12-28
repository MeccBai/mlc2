#[cfg(windows)]
mod support;
use std::{fs, process::Command};

fn compile(source: &str) -> std::process::Output {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("main.mml"), source).unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    Command::new(env!("CARGO_BIN_EXE_mlc"))
        .current_dir(root.path())
        .args(["ll", "main.mml", "--config", "config.toml"])
        .output()
        .unwrap()
}

#[test]
fn immutable_and_invalid_places_are_rejected() {
    for statement in [
        "val x=1; x+=2;",
        "const x=1; x-=2;",
        "var x=1; val p=@x; $p*=2;",
        "1/=2;",
        "var x=true; x%=false;",
        "var x:i8=1; x+=300;",
        "var x:i8=1; x+=200+100;",
        "var x:u32=1; x+=-1;",
        "unit P{v:i32;} var p=P{1}; p+=P{2};",
    ] {
        let output = compile(&format!("func main(){{{statement}}}"));
        assert!(!output.status.success(), "{statement}");
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("error:"), "{error}");
        assert!(!error.contains("panicked"), "{error}");
    }
}

#[test]
fn compound_assignment_rejects_mutation_of_its_borrowed_left_operand() {
    let scalar = compile(
        "func change(p:$mut i32)->i32{$p=100;return 2;} func main(){var x=1;x+=change(@mut x);}",
    );
    assert!(!scalar.status.success());
    assert!(
        String::from_utf8_lossy(&scalar.stderr).contains("Access conflicts with a live borrow"),
        "{scalar:?}"
    );
    let output = compile(
        r#"
        unit Pair { pub value:i32; }
        impl Pair {
            #[operator(Add)]#
            pub func add($self, other:$Pair)->Pair {
                return Pair{self->value + other->value};
            }
        }
        func change_pair(p:$mut Pair)->Pair { $p=Pair{100}; return Pair{2}; }
        func main() {
            var pair=Pair{1};
            pair += change_pair(@mut pair);
        }
    "#,
    );
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success() && error.contains("Access conflicts with a live borrow"),
        "{error}"
    );
}

#[test]
fn formatting_preserves_compound_operators() {
    let source = "func main(){var x=10;x+=1;x-=2;x*=3;x/=4;x%=5;}";
    let formatted = mlc_formatter::format(source).unwrap();
    for op in ["+=", "-=", "*=", "/=", "%="] {
        assert!(formatted.contains(&format!("x {op} ")), "{formatted}");
    }
    assert_eq!(mlc_formatter::format(&formatted).unwrap(), formatted);
}

#[cfg(windows)]
#[test]
fn arithmetic_and_places_run_with_single_target_evaluation() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("config.toml"), "").unwrap();
    fs::write(
        root.path().join("main.mml"),
        r#"
import std::meta;
generic Integer(T) = std::meta::is_integer(T);
unit Pair { pub value:i32; }
impl Pair {
    #[operator(Add)]#
    pub func add($self, other:$Pair, env extra:i32)->Pair {
        return Pair{self->value + other->value + extra};
    }
}
func index(count:$mut i32)->i32 { $count += 1; return 0; }
func change(p:$mut i32)->i32 { $p=100; return 2; }
func change_pair(p:$mut Pair)->Pair { $p=Pair{100}; return Pair{2}; }
func<T:Integer> add(p:$mut T,value:T) { $p += value; }
func reversed(a:$[i32:5])->[i32:5] { return [($a)[4],($a)[3],($a)[2],($a)[1],($a)[0]]; }
func main()->i32 {
    var x=20;
    x+=2; x-=4; x*=3; x/=2; x%=10;
    if(x!=7){return 1;}
    var u:u32=10; u+=2; u-=1; u*=3; u/=3; u%=5;
    if(u!=cast<u32>(1)){return 2;}
    var extra:u32=2; extra=4; u+=1+extra;
    if(u!=cast<u32>(6)){return 7;}
    add<u32>(@mut u,cast<u32>(2));
    if(u!=cast<u32>(8)){return 8;}
    var small:i8=0; small+=(300-1)-298;
    if(small!=cast<i8>(1)){return 12;}
    u+=(1+(1+extra));
    if(u!=cast<u32>(14)){return 13;}
    var f=10.0; f+=2.0; f-=4.0; f*=3.0; f/=2.0;
    if(f!=12.0){return 3;}
    var pair=Pair{5}; pair.value*=2;
    if(pair.value!=10){return 4;}
    val p=@mut x; $p+=2*3;
    if(x!=13){return 5;}
    var count=0; var a:[i32:1]=[10];
    a[index(@mut count)]+=2+3;
    if(count!=1 || a[0]!=15){return 6;}
    x=1; var separate=0; x+=change(@mut separate);
    if(x!=3 || separate!=100){return 9;}
    var alias = [1,2];
    alias = [alias[1],alias[0]];
    if(alias[0]!=2 || alias[1]!=1){return 10;}
    var sequence = [1,2,3,4,5];
    var reversed_once = reversed(@sequence);
    sequence = reversed(@sequence);
    if(reversed_once[0]!=5 || sequence[0]!=5 || sequence[4]!=1){return 11;}
    var pairs=[Pair{5}];
    var pair_index_calls=0;
    val rhs=Pair{2};
    anonymous env(extra=3) {
        pairs[index(@mut pair_index_calls)] += rhs;
        if(pairs[0].value!=10 || pair_index_calls!=1){return 14;}
        var changed=Pair{1};
        var touched=Pair{0};
        changed += change_pair(@mut touched);
        if(changed.value!=6 || touched.value!=100){return 16;}
    }
    if(pairs[0].add(@rhs,4).value!=16){return 15;}
    return 0;
}
"#,
    )
    .unwrap();
    let installation = std::path::Path::new(env!("CARGO_BIN_EXE_mlc"))
        .parent()
        .unwrap();
    let target = mlc_manifest::Target::default();
    for mode in ["--default", "--release", "--debug"] {
        let output = Command::new(env!("CARGO_BIN_EXE_mlc"))
            .current_dir(root.path())
            .args([
                "run",
                "main.mml",
                "--config",
                "config.toml",
                mode,
                "--linker",
            ])
            .arg(support::linker(installation, target))
            .arg("--runtime-dir")
            .arg(support::runtime(installation, target))
            .args(["--triplet", mlc_manifest::Target::default().triplet()])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{mode}: {output:?}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

use super::policy_program;

const TEMP_OWNER: &str = r#"
import c_std::io;
resource File:i32 {null=-1;deconstruct=close(self);}
#[unsafe]# func close(fd:i32)->i32{c_std::io::putchar(48+fd);return 0;}
unit Item {pub file:res<File>; pub id:i32;}
func make(id:i32)->Item {val h:res<File> = id;return Item{h,id};}
impl Item {pub func read($self)->i32{return self->id;}}
"#;

fn check_temporary_drops(body: &str, expected: &str) {
    let output = policy_program(&format!("{TEMP_OWNER}\n{body}"));
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.lines().last(), Some(expected), "{stdout}");
}

#[test]
fn projections_retain_only_the_temporary_root() {
    check_temporary_drops(
        r#"
unit Wrapper {pub item:Item;}
func pair()->[Item:2] {return [make(4),make(5)];}
func main()->i32 {
    val local=Wrapper{make(9)};
    if local.item.id != 9 {return 1;}
    if make(1).id != 1 {return 2;}
    if (Wrapper{make(2)}.item.id != 2) {return 3;}
    if make(3).read() != 3 {return 4;}
    if pair()[1].id != 5 {return 5;}
    if local.item.read() != 9 {return 6;}
    return 0;
}"#,
        "123549",
    );
}

#[test]
fn temporary_cleanup_respects_short_circuit_and_return() {
    check_temporary_drops(
        r#"
func read(n:i32)->i32 {return make(n).id;}
func probe(flag:bool)->bool {return flag && make(2).id == 2;}
func main()->i32 {
    if read(1) != 1 {return 1;}
    if probe(false) {return 2;}
    if !probe(true) {return 3;}
    val sum=make(3).id + make(4).id;
    if sum != 7 {return 4;}
    return 0;
}"#,
        "1243",
    );
}

#[test]
fn moved_field_of_temporary_leaves_siblings_to_drop() {
    check_temporary_drops(
        r#"
unit Pair {pub a:Item;pub b:Item;}
func pair()->Pair{return Pair{make(1),make(2)};}
func main()->i32 {
    val kept=pair().a;
    if kept.id != 1 {return 1;}
    if make(3).id != 3 {return 2;}
    return 0;
}"#,
        "231",
    );
}

#[test]
fn discarded_aggregate_and_global_initializer_release_their_temporaries() {
    check_temporary_drops(
        r#"
unit Wrapper {pub item:Item;}
global val number:i32=make(1).id;
func main()->i32 {
    Wrapper{make(2)};
    if number != 1 {return 1;}
    if make(3).id != 3 {return 2;}
    return 0;
}"#,
        "123",
    );
}

#[test]
fn heap_temporaries_live_through_index_deref_and_borrow() {
    check_temporary_drops(
        r#"
import std::mem;
#[unsafe]#
func heap(id:i32)->res $mut Item {
    var data:res=std::mem::null_alloc<Item>(1);
    data[0]=make(id);
    return data;
}
func read(x:$Item)->i32 {return x->id;}
func main()->i32 {
    if heap(1)[0].id != 1 {return 1;}
    if ($heap(2)).id != 2 {return 2;}
    if read(@make(3)) != 3 {return 3;}
    return 0;
}"#,
        "123",
    );
}

use super::*;

#[test]
fn injects_only_direct_exact_union_candidates() {
    valid(
        r#"
        union Value = i32 | bool | str;
        union Outer = Value | f64;
        unit Holder {pub value:Value;}
        func take(v:Value) {}
        func choose(b:bool)->Value { return if b {1} else {false}; }
        func select(n:i32)->Value {return match n {1=>42, _=>"no"};}
        func main(){
            var v:Value=42;
            v="ok";
            take(false);
            val h=Holder{1};
            val a:[Value:2]=[1,true];
            val n:Outer=v;
            val m:Outer=Value{42};
        }
    "#,
    );
    for source in [
        "union N=i64|bool;func main(){val x:N=1;}",
        "union N=i64|bool;func take(x:N){}func main(){take(1);}",
        "union I=i32|bool;union O=I|str;func f()->O{return 1;}",
        "union I=i32|bool;union O=i32|bool;func f(x:I)->O{return x;}",
        "union V=$i32|bool;func main(){var x=1;val v:V=@mut x;}",
        "union V=i32|bool;func f(x:V)->i32{return x;}",
    ] {
        invalid_semantics(source);
    }
}

#[test]
fn generic_union_patterns_use_the_unique_declared_candidate() {
    valid(
        "unit Box<T>{pub value:T;}; using Item = Box; union V = Box<i32> | bool;
        func main(){var x=V{Box{1}};match(y=@mut x){Item=>{y->value=2;},bool=>{}}}",
    );
    valid(
        "unit Box<T>{pub value:T;}; union V = Box<i32> | Box<bool>;
        func main(){var x=V{Box<i32>{1}};match(y=@x){Box<i32> =>{},Box<bool> =>{}}}",
    );
}

#[test]
fn short_patterns_preserve_exhaustiveness_and_duplicate_checks() {
    for (other, arms, message) in [
        (
            "Box<bool>",
            "Box<i32> =>{},Box=>{}",
            "Multiple union variants match",
        ),
        ("bool", "Box=>{}", "must be exhaustive"),
        (
            "bool",
            "Box=>{},Box<i32> =>{},bool=>{}",
            "Duplicate union match branch",
        ),
        ("bool", "Box<bool> =>{},bool=>{}", "is not a candidate"),
    ] {
        let source = format!(
            "unit Box<T>{{pub value:T;}};union V = Box<i32> | {other};func main(){{var x=V{{Box<i32>{{1}}}};match(y=@x){{{arms}}}}}"
        );
        let ast = invalid_semantics(&source);
        let errors = ast.config.error_handle().render(&source);
        assert!(errors.contains(message), "{errors}");
    }
}

#[test]
fn owned_and_borrowed_receivers_have_distinct_contracts() {
    valid(
        "unit P{pub x:i32;};impl P { pub func read(self)->i32{return self.x;} }func main(){val p=P{3};var n=p.read();}",
    );
    invalid_semantics("unit P{pub x:i32;};impl P { pub func bad(self){self.x=1;} }");
    invalid_semantics(
        "unit P{};impl P { pub func take(self){} }func main(){var p=P{};var r=@p;r->take();}",
    );
    invalid_semantics(
        "unit P{};impl P { pub func read(self)->i32{return 1;} }func<T> use_it(x:$T)->i32{return x->read();}func main(){val p=P{};use_it(@p);}",
    );
    valid("union V = i32 | f64;func main(){var x=V{1};match(y=x){i32=>{var z=y+1;},f64=>{}}}");
}

#[test]
fn unions_construct_match_and_specialize() {
    for source in [
        "union Number = i32 | f64; func main()->i32{var x=Number{1};match(y=@mut x){i32=>{$y=2;},f64=>{}}return 0;}",
        "unit Success<T>{pub value:T;};unit Failed<E>{pub error:E;};union<T,E> Result = Success<T> | Failed<E>;func main(){var x=Result<i32,i32>{Success<i32>{1}};match(y=@x){Success<i32> =>{var n=y->value;},Failed<i32> =>{var n=y->error;}}}",
        "union Value = i32 | f64;impl Value { pub func inspect($self)->i32{match(y=self){i32=>{return $y;},f64=>{return 0;}}} }func main()->i32{var x=Value{1};return x.inspect();}",
        "union V = i32 | f64;func main(){var x=V{1};val r=@mut x;match(y=r){i32=>{$y=2;},f64=>{}}}",
        "union V = i32 | f64;func main(){var x=V{1};val r=@x;match(y=(r)){i32=>{var n=$y;},f64=>{}}}",
        "union V = i32 | f64;unit Holder{pub reference:$mut V;};func identity(r:$mut V)->$mut V{return r;}func main(){var x=V{1};var holder=Holder{@mut x};match(y=holder.reference){i32=>{$y=2;},f64=>{}}match(y=identity(@mut x)){i32=>{$y=3;},f64=>{}}}",
    ] {
        valid(source);
    }
}

#[test]
fn union_errors_submit_without_panics() {
    for source in [
        "union V = i32 | i32;func main(){}",
        "union<T,E> V = T | E;func main(){var x=V<i32,i32>{1};}",
        "union V = i32 | f64;func main(){var x=V{true};}",
        "union V = i32 | f64;func main(){var x=V{};}",
        "union V = i32 | f64;func main(){var x=V{1};match(y=x){i32=>{var z=$y;},f64=>{}}}",
        "union V = i32 | f64;func main(){var x=V{1};match(y=@x){i32=>{}}}",
        "union V = i32 | f64;func main(){var x=V{1};match(y=@x){i32=>{},i32=>{},f64=>{}}}",
        "union V = i32 | f64;func main(){var x=V{1};match(y=@x){i32=>{},bool=>{}}}",
        "union V = i32 | f64;func main(){var x=V{1};match(y=@x){i32=>{$y=2;},f64=>{}}}",
        "union V = i32 | f64;func main(){var x=V{1};val r=@x;match(y=r){i32=>{$y=2;},f64=>{}}}",
        "union V = i32 | f64;func main(){var n=1;match(y=@n){i32=>{},f64=>{}}}",
        "union V = i32 | f64;func main(){var x=V{1};match(x){_=>{}}}",
        "union V = i32 | f64;func main(){match(y=@V{1}){i32=>{},f64=>{}}}",
        "union V = i32 | f64;func main(){var x=V{1};var r=@x;match(y=@r){i32=>{},f64=>{}}}",
    ] {
        assert!(build(source).config.is_poisoned(), "{source}");
    }
}

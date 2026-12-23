use super::*;
use crate::ast::linear::{Callee, ExprInst};
use crate::diagnostic::error::IllegalUseError;

const ADD: &str = r#"
unit Point { pub x:i32; };
#[operator(Add)]#
pub Point::func add($self, other:$Point) -> Point {
    return Point{self->x + other->x};
}
"#;

#[test]
fn unit_operators_lower_to_interface_calls_and_keep_precedence() {
    let ast = valid(&format!(
        r#"
{ADD}
#[operator(Mul)]#
pub Point::func mul($self, other:$Point) -> Point {{
    return Point{{self->x * other->x}};
}}
func main() -> i32 {{
    var a = Point{{2}};
    var b = Point{{3}};
    var c = Point{{4}};
    var result = a+b*c;
    result += a;
    return result.x;
}}
"#
    ));
    let function = ast
        .body
        .iter()
        .find_map(|function| match function {
            Function::Func(body) if ast.symbols.functions.get(body.symbol).name == "main" => {
                Some(body)
            }
            _ => None,
        })
        .unwrap();
    let ir = function.elir.as_ref().unwrap();
    let calls: Vec<_> = ir
        .instruction_stream()
        .iter()
        .filter_map(|instruction| match instruction {
            ExprInst::Call {
                callee: Callee::Interface(index),
                ..
            } => Some(ast.symbols.interfaces.get(*index).name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(calls, ["::Point::mul", "::Point::add", "::Point::add"]);
}

#[test]
fn missing_overload_environment_still_allows_explicit_method_call() {
    let declaration = r#"
unit Point { pub x:i32; };
#[operator(Add)]#
pub Point::func add($self, other:$Point, env scale:i32) -> Point {
    return Point{self->x + other->x*scale};
}
"#;
    valid(&format!(
        r#"
{declaration}
func main() {{
    var left=Point{{1}};
    var right=Point{{2}};
    left.add(@right, 3);
    anonymous env(scale=4) {{ left+right; }}
}}
"#
    ));
    let ast = invalid_semantics(&format!(
        "{declaration} func main(){{var a=Point{{1}};a+a;}}"
    ));
    assert!(matches!(
        ast.config.error_handle().first_error(),
        Some(CompileError::IllegalUse(
            IllegalUseError::InvalidOperator { .. }
        ))
    ));
}

#[test]
fn overload_declarations_and_operands_are_checked() {
    for source in [
        format!(
            "{ADD} #[operator(Add)]# pub Point::func second($self, other:$Point)->Point {{return Point{{0}};}}"
        ),
        format!("{ADD} func main(){{var a=Point{{1}};a+1;}}"),
        ADD.replace("add($self", "add($mut self"),
        ADD.replace("pub Point::", "Point::"),
        ADD.replace("operator(Add)", "operator(Unknown)"),
        ADD.replace("-> Point", "-> i32"),
        ADD.replace("other:$Point", "other:$mut Point"),
        "#[operator(Add)]# func f() {}".into(),
    ] {
        let ast = invalid_semantics(&source);
        assert!(
            matches!(
                ast.config.error_handle().first_error(),
                Some(CompileError::IllegalUse(
                    IllegalUseError::InvalidOperator { .. }
                ))
            ),
            "{source}"
        );
    }
}

#[test]
fn a_generic_unit_overload_instantiates_for_matching_operands() {
    valid(
        r#"
unit Box<T> { pub value:T; };
#[operator(Add)]#
pub Box<T>::func add($self, other:$Box<T>) -> Box<T> {return Box<T>{other->value};}
func main() {var a=Box<i32>{1};var b=Box<i32>{2};a+b;}
"#,
    );
}

#[test]
fn call_operator_uses_method_receivers_and_arguments() {
    for source in [
        "unit Adder{pub n:i32;}#[operator(Call)]# pub Adder::func invoke($self,x:i32)->i32{return self->n+x;} func main()->i32{val f=Adder{1};return f(2);}",
        "unit A{}#[operator(CallOnce)]# pub A::func run(self){} func main(){val a=A{};a();}",
        "unit A{}#[operator(CallMut)]# pub A::func run($mut self,env key:i32)->i32{return key;}func main(){var a=A{};anonymous env(key=2){a();}}",
        "unit A{}#[operator(Call)]# pub A::func<T> run($self,x:T)->T{return x;}func main(){val a=A{};a(2);}",
        "generic Invoke(F)=interface F {#[operator(Call)]# func run($self,n:i32)->i32;};func<F:Invoke> apply(f:F)->i32{return f(2);}func id(n:i32)->i32{return n;}func main()->i32{return apply(function_get(id));}",
    ] {
        valid(source);
    }
    for source in [
        "unit A{}#[operator(Call)]# pub A::func run(){}",
        "unit A{}#[operator(Call)]# pub A::func run(self){}",
        "unit A{}#[operator(CallMut)]# pub A::func run($self){}",
        "unit A{}#[operator(CallOnce)]# pub A::func run($mut self){}",
        "unit A{}#[operator(CallMut)]# pub A::func run($mut self){}func main(){val a=A{};a();}",
        "unit A{}#[operator(Call),operator(CallMut)]# pub A::func run($self){}",
        "unit A{}#[operator(Call)]# pub A::func run($self){}#[operator(CallOnce)]# pub A::func run2(self){}",
        "unit A{}#[operator(Call)]# pub A::func run($mut self){}func main(){val a=A{};a();}",
        "unit A{}#[operator(Call)]# pub A::func run($self,n:i32){}func main(){val a=A{};a();}",
        "func<F> take(f:F){f();}func main(){take(1);}",
    ] {
        invalid_semantics(source);
    }
}

#[test]
fn index_prefers_mutable_receivers_and_preserves_explicit_dereference() {
    let methods = r#"
unit Cell { pub x:i32; };
#[operator(Index)]#
pub Cell::func at($self, i:i32)->$i32 { return @self->x; }
#[operator(IndexMut)]#
pub Cell::func at_mut($mut self, i:i32)->$mut i32 { return @mut self->x; }
"#;
    valid(&format!(
        "{methods} func main()->i32 {{
        var a=Cell{{0}};
        $a[0]=7;
        val b=Cell{{1}};
        return $b[0];
    }}"
    ));
    invalid_semantics(&format!(
        "{methods} func main(){{val a=Cell{{0}}; $a[0]=7;}}"
    ));
    let conflict = format!(
        "{methods} #[operator(IndexMut)]# pub Cell::func other($mut self, i:i32)->i32 {{return i;}}"
    );
    invalid_semantics(&format!("{conflict} func main(){{var a=Cell{{0}}; a[0];}}"));
    valid(&format!(
        "{conflict} func main(){{var a=Cell{{0}}; $a.at_mut(0)=2;}}"
    ));
}

#[test]
fn index_overload_accepts_one_integer_and_optional_environment() {
    let declaration = r#"
unit Table { pub x:i32; };
#[operator(Index)]#
pub Table::func at($self, i:i32, env offset:i32) -> i32 {
    return self->x + i + offset;
}
"#;
    valid(&format!(
        "{declaration} func main() {{ var t=Table{{1}}; anonymous env(offset=2) {{ val x=t[3]+1; }} }}"
    ));
    let plain = declaration
        .replace(", env offset:i32", "")
        .replace(" + offset", "");
    valid(&format!(
        "{plain} func main()->i32 {{ var t=Table{{1}}; return t[2]; }}"
    ));
    invalid_semantics(&format!(
        "{declaration} func main() {{ var t=Table{{1}}; t[0]; }}"
    ));
    invalid_semantics(&format!(
        "{plain} func main() {{ var t=Table{{1}}; t[true]; }}"
    ));
    for params in ["", ", i:bool", ", i:i32, j:i32"] {
        invalid_semantics(&format!(
            "unit A {{}}; #[operator(Index)]# pub A::func at($self{params})->i32 {{return 0;}}"
        ));
    }
    invalid_semantics("unit A {}; #[operator(Index)]# pub A::func at($self, i:i32) {}");
    invalid_semantics(
        "unit A {}; #[operator(IndexMut)]# pub A::func at($self, i:i32)->i32 {return i;}",
    );
    invalid_semantics(
        "unit A {}; #[operator(Index)]# pub A::func at($mut self, i:i32)->i32 {return i;}",
    );
}

#[test]
fn generic_operators_resolve_on_concrete_instances() {
    valid(&format!(
        r#"{ADD}
        generic Addable(S)=interface S {{#[operator(Add)]# func add($self,other:$S)->S;}};
        func<T:Addable> sum(a:T,b:T)->T{{return a+b;}}
        func<T:Addable> twice(a:T)->T{{return a+a;}}
        func main(){{val p=sum(Point{{1}},Point{{2}});val f=sum(1.0,2.0);val n=twice(3);}}"#
    ));
    valid(
        "func<T> read(x:[T:2])->T{return x[0];} func<T> write(var x:[T:2],v:T){x[0]=v;}
           func main(){var a:[i32:2]=[1,2];read(a);write(a,1);}",
    );
    for expr in ["x+x", "x==x", "x[0]"] {
        invalid_semantics(&format!(
            "unit Empty {{}}; func<T> test(x:T){{val y={expr};}} func main(){{test(Empty{{}});}}"
        ));
    }
}

const DEREF: &str = r#"
unit Holder<T> { pub item:T; };
#[operator(DerefMut)]#
pub Holder<U>::func write($mut self)->$mut U { return @mut self->item; }
#[operator(Deref)]#
pub Holder<T>::func read($self)->$T { return @self->item; }
unit Point { pub x:i32; };
pub Point::func inc($mut self) { self->x+=1; }
pub Point::func value($self)->i32 { return self->x; }
"#;

#[test]
fn deref_projection_chooses_receiver_and_stops_after_one_layer() {
    valid(&format!(
        "{DEREF} func main()->i32 {{
        var nested=Holder{{Holder{{Point{{4}}}}}};
        nested->item.inc();
        var a=Holder{{1}}; $a+=2;
        var b=Holder{{Point{{2}}}}; b->x=3; b->inc();
        val p=@mut b->x; $p+=1;
        val c=Holder{{Holder{{Point{{7}}}}}};
        return $a+b->value()+($c)->x;
    }}"
    ));
    for body in [
        "val a=Holder{1}; $a=2;",
        "val a=Holder{Point{1}}; a->inc();",
        "val a=Holder{Holder{Point{1}}}; val x=a->x;",
        "val a=Holder{Holder{Point{1}}}; val x=a->value();",
    ] {
        invalid_semantics(&format!("{DEREF} func main(){{ {body} }}"));
    }
}

#[test]
fn deref_checks_signature_and_pairing() {
    for methods in [
        "#[operator(DerefMut)]# pub A::func m($mut self)->$mut i32;",
        "#[operator(Deref)]# pub A::func r($self)->i32;",
        "#[operator(Deref)]# pub A::func r($self)->$mut i32;",
        "#[operator(Deref)]# pub A::func r($self,x:i32)->$i32;",
        "#[operator(Deref)]# pub A::func r($self)->$i32; #[operator(DerefMut)]# pub A::func m($mut self)->$mut u32;",
    ] {
        invalid_semantics(&format!("unit A {{}}; {methods}"));
    }
}

#[test]
fn generic_deref_accepts_environment() {
    valid(
        r#"
unit Cell { pub x:i32; };
#[operator(Deref)]#
pub Cell::func read($self, env scale:i32)->$i32 { return @self->x; }
generic Readable(T)=interface T {#[operator(Deref)]# func read($self,env scale:i32)->$i32;};
func<T:Readable> value(c:T)->i32 { anonymous env(scale=2) {return $c;} }
func main()->i32 {return value(Cell{1});}
"#,
    );
}

#[test]
fn generic_call_respects_concrete_receiver_mutability() {
    let method = "generic Invoke(F)=interface F {#[operator(CallMut)]# func run($mut self);};
        unit A{} #[operator(CallMut)]# pub A::func run($mut self){}";
    valid(&format!(
        "{method} func<F:Invoke> apply(var f:F){{f();}}func main(){{apply(A{{}});}}"
    ));
    invalid_semantics(&format!(
        "{method} func<F:Invoke> apply(f:F){{f();}}func main(){{apply(A{{}});}}"
    ));
}

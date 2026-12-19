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
    let ir = function.eir.as_ref().unwrap();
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
fn generic_operator_requirements() {
    valid(&format!(
        r#"{ADD}
        generic Addable {{ std::generic::operator<Add>; }};
        generic Numeric {{ std::generic::is_integer; }};
        generic Both = Addable && Numeric;
        func<T:Addable> sum(a:T,b:T)->T{{return a+b;}}
        func<T:Both> twice(a:T)->T{{return a+a;}}
        func main(){{val p=sum(Point{{1}},Point{{2}});val f=sum(1.0,2.0);val n=twice(3);}}"#
    ));
    valid("generic Read {std::generic::operator<Index>;} generic Write {std::generic::operator<IndexMut>;}
        func<T:Read> read(x:T){} func<T:Write> write(x:T){} func main(){var a:[i32:2]=[1,2];read(a);write(a);}");
    for tag in ["Add", "Eq", "Index", "IndexMut"] {
        let ast = invalid_semantics(&format!(
            "unit Empty {{}}; generic Bound {{std::generic::operator<{tag}>;}} func<T:Bound> test(x:T){{}} func main(){{test(Empty{{}});}}"
        ));
        assert!(
            matches!(ast.config.error_handle().first_error(),Some(CompileError::IllegalUse(IllegalUseError::RequirementUnmet{requirement,..})) if requirement==format!("std::generic::operator<{tag}>")),
            "{:?}",
            ast.config.error_handle()
        );
    }
    invalid_semantics("generic Invalid {std::generic::operator<Unknown>;}");
}

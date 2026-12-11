use super::*;
use crate::ast::linear::{Callee, ExprInst};
use crate::diagnostic::error::IllegalUseError;

const ADD: &str = r#"
unit Point { pub x:i32; };
#[operator(Add)]#
pub Point::func add(self, other:$Point) -> Point {
    return Point{self->x + other->x};
}
"#;

#[test]
fn unit_operators_lower_to_interface_calls_and_keep_precedence() {
    let ast = valid(&format!(
        r#"
{ADD}
#[operator(Mul)]#
pub Point::func mul(self, other:$Point) -> Point {{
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
pub Point::func add(self, other:$Point, env scale:i32) -> Point {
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
            "{ADD} #[operator(Add)]# pub Point::func second(self, other:$Point)->Point {{return Point{{0}};}}"
        ),
        format!("{ADD} func main(){{var a=Point{{1}};a+1;}}"),
        ADD.replace("add(self", "add(mut self"),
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
pub Box<T>::func add(self, other:$Box<T>) -> Box<T> {return Box<T>{other->value};}
func main() {var a=Box<i32>{1};var b=Box<i32>{2};a+b;}
"#,
    );
}

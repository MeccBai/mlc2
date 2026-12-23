use super::*;
use crate::ast::linear::{ExprInst, Stmt};
use crate::ast::ops::*;
use mlc_syntax::operators::Operator;

#[test]
fn resource_null_sentinel_is_not_a_function_call() {
    invalid_syntax("resource Handle:$i32{null=std::mem::address(0);deconstruct=release(self);}");
}

#[test]
fn elir_constants_preserve_precedence_and_grouping() {
    let ast = valid("func main(){const a=1+2*3;const b=20/3%2;const c=10-3-2;const d=(1+2)*3;}");
    for (statement, expected) in main_body(&ast).iter().zip(["7", "0", "5", "9"]) {
        assert_eq!(scalar_initializer(statement).value, expected);
    }
}

#[test]
fn elir_constant_float_operations_preserve_width() {
    let ast = valid("func main(){const a=cast<f32>(5.5)%cast<f32>(2.0);const b=5.5%2.0;}");
    for (statement, ty) in main_body(&ast).iter().zip(["f32", "f64"]) {
        let value = scalar_initializer(statement);
        assert_eq!(value.value, "1.5");
        assert_eq!(value.ty.format(&ast.symbols), ty);
    }
}

#[test]
fn elir_retains_unfolded_runtime_arithmetic() {
    let source = "func main(){var c=2147483647+1;}";
    let diagnostics = build(source).config.error_handle().diagnostics(source);
    assert_eq!(diagnostics.len(), 1);
    assert!(diagnostics[0].message.contains("[Safe] integer overflow"));
    let ast = valid("func main(divisor:i32){var a=2+3;var b=1/divisor;var c=2147483647+divisor;}");
    let body = ast.body[0].elir().unwrap();
    for (statement, expected) in body
        .statements()
        .iter()
        .filter_map(|statement| match statement {
            Stmt::Declare { initializer, .. } => Some(initializer),
            _ => None,
        })
        .zip([Operator::Add, Operator::Divide, Operator::Add])
    {
        assert!(body.instructions(*statement).iter().any(
            |instruction| matches!(instruction, ExprInst::Binary { op, .. } if *op == expected)
        ));
    }
}

#[test]
fn elir_checks_numeric_initializers_and_call_arguments_separately() {
    valid("func take(value:u8){} func main(){var value:u8=100;take(value);}");
    invalid_semantics("func take(value:u8){} func main(){take(100);}");
}

#[test]
fn elir_generic_calls_infer_fresh_types_and_report_conflicts() {
    valid("func<T> pair(a:T,b:T)->T{return a;}func main(){var a=pair(1,2);var b=pair(1.0,2.0);}");
    invalid_semantics("func<T> pair(a:T,b:T)->T{return a;}func main(){pair(1,2.0);}");
}

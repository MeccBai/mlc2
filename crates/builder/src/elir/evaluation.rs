//! Eligibility and dispatch for optional ELIR folding. Required constants are handled by Core.
use mlc_semantic::ast::{config::FileId, symbols::PackageSymbolTable};
// A deliberately small whitelist avoids folding observable effects and any operation
// whose traps or representation are target-specific.
pub(super) fn fold_constants(
    body: &mut mlc_semantic::ast::linear::LinearBody,
    file: FileId,
    package: &PackageSymbolTable,
) {
    use mlc_semantic::ast::{
        linear::{ConstantData, ExprInst, ExprResult},
        types::{CompileType, base_type::DataType},
    };
    use mlc_syntax::operators::Operator;

    let scalar_type = |ty| {
        matches!(package.get_type(ty).unqualified(package),
        CompileType::Base(base)
            if matches!(base.data_type(), DataType::Integer | DataType::Boolean))
    };
    let operand = |v: &ExprResult| match v {
        ExprResult::Const { literal, .. } => !literal.ty.is_empty() && scalar_type(literal.ty),
        ExprResult::Value(_) => true,
        ExprResult::TypedValue(v) => scalar_type(v.ty),
        _ => false,
    };
    let interpreter = mlc_interpreter::Interpreter::for_constants(file, package);
    let mut constants = Vec::new();
    for expr in body.expressions() {
        let instructions = body.instructions(expr);
        if instructions.is_empty()
            || !instructions.iter().all(|instruction| match instruction {
                ExprInst::Prepare { source, target, .. } => {
                    operand(source) && target.is_none_or(scalar_type)
                }
                ExprInst::Copy { source, .. } | ExprInst::Read { source, .. } => operand(source),
                ExprInst::Binary {
                    left, op, right, ..
                } => {
                    (matches!(op, Operator::Add | Operator::Subtract | Operator::Multiply)
                        || op.is_comparison())
                        && operand(left)
                        && operand(right)
                }
                _ => false,
            })
        {
            continue;
        }
        if let Ok(ConstantData::Scalar(value)) = interpreter.fold(body, expr)
            && !value.ty.is_empty()
            && scalar_type(value.ty)
        {
            constants.push((expr, value));
        }
    }
    if !constants.is_empty() {
        body.fold_scalars(constants);
    }
}

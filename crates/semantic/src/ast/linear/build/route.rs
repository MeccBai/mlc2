use super::*;
use crate::ast::{FuncIndex, arena::InterfaceIndex};
use crate::parser::out::TempPath;
use mlc_expression::route::{self, Route, Symbol};

impl route::Lookup<FuncIndex, InterfaceIndex, TypeIndex> for ExpressionHost<'_> {
    fn matches_owner(&self, ty: TypeIndex, owner: &[String]) -> bool {
        crate::infer::application(ty, self.symbols).is_some_and(|app| {
            crate::ast::symbols::resolver::generic_unit(
                self.config,
                &owner.join("::"),
                self.symbols,
            ) == Some(app)
        })
    }
    fn symbol(&self, path: &TempPath) -> Symbol<FuncIndex, InterfaceIndex> {
        use crate::ast::symbols::PathSymbol;
        match self.symbols.resolve_path(self.config, path, self.context) {
            None => Symbol::Missing,
            Some(PathSymbol::Function { index, generic }) => Symbol::Function(
                index,
                generic,
                self.symbols.get_function(index, generic).builtin(),
            ),
            Some(PathSymbol::Interface { index, generic }) => Symbol::Method(index, generic),
            Some(PathSymbol::Variable(_)) => Symbol::Variable,
            _ => Symbol::Other,
        }
    }
}

pub(super) fn resolve_call_expression(
    config: &mut Config,
    callee: crate::parser::out::TempCallee,
    args: Vec<Spanned<TempExpr>>,
    expected: Option<TypeIndex>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, EirError> {
    let args = expand::list(config, args, symbols, context)?;

    let host = ExpressionHost {
        config,
        symbols,
        context,
    };
    match route::select(&host, callee, expected, span) {
        Route::Associated(owner, name) => {
            interface::associated(config, owner, &name, args, span, symbols, context)
        }
        Route::Member(base, name, name_span, indirect, types, at) => interface::member(
            config, base, &name, name_span, indirect, types, args, at, span, symbols, context,
        ),
        Route::Number(kind, bits, signed, value) => {
            if !args.is_empty() {
                return Err(illegal(
                    config,
                    IllegalUseError::ArgumentCountMismatch,
                    span,
                ));
            }
            let ty = symbols.get_base(kind, bits, signed);
            Ok(scalar_constant(ConstValue { ty, value }, span))
        }
        Route::Address(types) => {
            builtin::function_address(config, types, args, span, symbols, context)
        }
        Route::Indirect(pipe) => call::indirect(config, args, pipe, span, symbols, context),
        Route::Builtin(index, definition, types) => builtin::resolve_builtin(
            config, index, definition, types, args, span, symbols, context,
        ),
        Route::InferredOwner(owner, name) => {
            interface::associated_owner(config, owner, &name, args, span, symbols, context)
        }
        Route::Method(index, generic, types, pipe) => interface::path_call(
            config, index, generic, types, args, pipe, span, symbols, context,
        ),
        Route::Function(target, callee) => call::resolve_call(
            config, target, args, callee, expected, span, symbols, context,
        ),
        Route::Value(expr, types, pipe) => {
            let at = expr.1;
            let value = resolve_access(config, expr, Access::Call, symbols, context)?;
            call::value(config, value, at, types, args, pipe, span, symbols, context)
        }
        Route::InvalidGenerics => Err(illegal(config, IllegalUseError::GenericCountMismatch, span)),
        Route::Unsupported => Err(illegal(
            config,
            IllegalUseError::UnsupportedGenericCall,
            span,
        )),
        Route::Unresolved(path) => Err(call::unresolved(
            config,
            path.as_ref(),
            symbols,
            context,
            span,
        )),
    }
}

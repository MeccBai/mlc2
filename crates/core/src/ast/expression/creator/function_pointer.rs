use super::*;
use crate::ast::{
    symbols::{PathSymbol, StatementContext},
    types::FunctionType,
};
use crate::parser::out::{Span, TempPath, TempType};

impl Expression {
    pub(super) fn new_member_callable(
        config: &mut Config,
        callee: Spanned<TempExpr>,
        args: Vec<Spanned<TempExpr>>,
        span: Span,
        symbols: &mut dyn Resolution,
        context: Option<&StatementContext>,
    ) -> Self {
        let TempExpr::Member {
            base,
            indirect,
            name,
            ..
        } = &callee.0
        else {
            unreachable!()
        };
        let owner = Self::new(config, (**base).clone(), symbols, context);
        if config.is_poisoned() {
            return Self::Poison(span);
        }
        let owner_type = owner.type_inference(config, symbols);
        let mut ty = owner_type;
        let indirect_ref = *indirect && !ty.is_empty() && ty.is_ref(symbols);
        if indirect_ref {
            ty = ty.deref(symbols).unwrap();
        }
        if name == "first_byte"
            && (!*indirect || indirect_ref)
            && !ty.is_empty()
            && matches!(symbols.get_type(ty).unqualified(), CompileType::Str)
        {
            if !args.is_empty() {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::ArgumentCountMismatch),
                    span,
                );
                return Self::Poison(span);
            }
            let owner = if *indirect {
                Self::UnaryExprE(
                    UnaryExpr::checked_operator(
                        crate::ast::expression::operators::Operator::Dereference,
                        CompAtom::from_expr(owner),
                        owner_type,
                        symbols,
                    ),
                    span,
                )
            } else {
                owner
            };
            let definition = crate::ast::builtins::lookup("str::first_byte").unwrap();
            let owner = owner.const_fold(config, symbols);
            return Self::new_builtin_with_values(
                config,
                definition,
                TypeIndex::empty(),
                vec![owner],
                span,
                symbols,
            )
            .const_fold(config, symbols);
        }
        let has_field = !ty.is_empty()
            && matches!(symbols.get_type(ty).unqualified(), CompileType::Unit(unit) if unit.get_member(name).is_some());
        if has_field {
            let callee = Self::new(config, callee, symbols, context);
            Self::new_indirect_call(config, callee, args, span, symbols, context)
        } else {
            Self::new_interface_call(config, callee, args, span, symbols, context)
        }
    }
    pub(super) fn new_function_pointer(
        config: &mut Config,
        generics: Vec<Spanned<TempType>>,
        mut args: Vec<Spanned<TempExpr>>,
        span: Span,
        symbols: &mut dyn Resolution,
        context: Option<&StatementContext>,
    ) -> Self {
        if args.len() != 1 {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::ArgumentCountMismatch),
                span,
            );
            return Self::Poison(span);
        }
        let (TempExpr::Path(path), arg_span) = args.remove(0) else {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::SymbolNotCallable),
                span,
            );
            return Self::Poison(span);
        };
        let Some(PathSymbol::Function { mut index, generic }) =
            symbols.resolve_path(config, &path, context)
        else {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::SymbolNotCallable),
                arg_span,
            );
            return Self::Poison(span);
        };
        let symbol = symbols.get_function(index, generic).clone();
        if symbol.builtin().is_some() {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::UnsupportedSymbolValue),
                arg_span,
            );
            return Self::Poison(span);
        }
        if symbol.generics.len() != generics.len() {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
                span,
            );
            return Self::Poison(span);
        }
        if generic {
            let types = generics
                .into_iter()
                .map(|ty| {
                    resolve_type(
                        config,
                        ty,
                        symbols,
                        context.map(|ctx| ctx as &dyn crate::ast::types::TypeContext),
                    )
                })
                .collect::<Option<Vec<_>>>();
            let Some(types) = types else {
                return Self::Poison(span);
            };
            if types.iter().any(|ty| ty.is_generic(symbols)) {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::UnsupportedGenericCall),
                    span,
                );
                return Self::Poison(span);
            }
            let bindings = symbol
                .generics
                .iter()
                .zip(types)
                .map(|(name, ty)| (symbol.generic_map[name], ty))
                .collect();
            index = index.instantiation(
                config,
                &bindings,
                symbols,
                context.and_then(|ctx| ctx.instantiation_actives()),
                span,
            );
            if config.is_poisoned() {
                return Self::Poison(span);
            }
        }
        let signature = FunctionType::new(index, symbols.get_function_regular(index));
        let name = signature.format(symbols);
        let ty = symbols
            .local_mut()
            .types
            .insert(name, CompileType::Function(signature));
        Self::UnaryExprE(
            UnaryExpr::Function {
                function: index,
                ty,
            },
            span,
        )
    }

    pub(super) fn new_indirect_call(
        config: &mut Config,
        callee: Expression,
        args: Vec<Spanned<TempExpr>>,
        span: Span,
        symbols: &mut dyn Resolution,
        context: Option<&StatementContext>,
    ) -> Self {
        if callee.is_poisoned() {
            return Self::Poison(span);
        }
        let ty = callee.type_inference(config, symbols);
        let Some(signature) = (!ty.is_empty())
            .then(|| symbols.get_type(ty).unqualified())
            .and_then(|ty| match ty {
                CompileType::Function(signature) => Some(signature.signature),
                _ => None,
            })
        else {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::SymbolNotCallable),
                span,
            );
            return Self::Poison(span);
        };
        let args = args
            .into_iter()
            .map(|arg| Self::new(config, arg, symbols, context))
            .collect::<Vec<_>>();
        let parameters = symbols.get_function_regular(signature).params.clone();
        if !Self::check_function_args(config, signature, &args, symbols, span) {
            return Self::Poison(span);
        }
        Self::FuncCallE(
            FuncCall {
                pipeline: false,
                callee: Some(Box::new(callee)),
                func: EnumBool::False(signature),
                args,
            },
            span,
        )
    }

    pub(super) fn is_function_builtin(path: &TempPath) -> bool {
        path.segments == ["std", "function"]
    }
}

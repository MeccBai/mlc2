use super::*;

impl Expression {
    pub(in crate::ast) fn resolve_initializer(
        config: &mut Config,
        target: Option<Spanned<crate::parser::out::TempType>>,
        values: Vec<Spanned<TempExpr>>,
        span: crate::parser::out::Span,
        symbols: &mut dyn Resolution,
        context: Option<&crate::ast::symbols::StatementContext>,
    ) -> Option<InitialList> {
        let values = values
            .into_iter()
            .map(|value| {
                let expr = Expression::new(config, value, symbols, context);
                expr
            })
            .collect::<Vec<_>>();

        let ty = match target {
            Some(t) => resolve_type(
                config,
                t,
                symbols,
                context.map(|context| context as &dyn crate::ast::types::TypeContext),
            ),
            None => None,
        };

        if let Some(owner) = ty {
            if values.is_empty()
                && let CompileType::List(array) = symbols.get_type(owner).unqualified()
            {
                if array.length > 0 && array.element_type.contains_function_pointer(symbols) {
                    config.submit_error(
                        CompileError::IllegalUse(
                            IllegalUseError::FunctionPointerRequiresInitializer,
                        ),
                        span,
                    );
                    return None;
                }
                return Some(InitialList::Array { ty: owner, values });
            }
            if let CompileType::Unit(unit) = symbols.get_type(owner).unqualified() {
                if let Some(variant) = &unit.variant {
                    let candidates = variant.candidates.clone();
                    if values.len() != 1 {
                        config.submit_error(
                            CompileError::IllegalUse(IllegalUseError::InvalidUnion {
                                reason: "Union construction requires exactly one candidate value"
                                    .into(),
                            }),
                            span,
                        );
                        return None;
                    }
                    let source = values[0].type_inference(config, symbols);
                    if source.is_empty()
                        || !candidates.iter().any(|candidate| {
                            symbols.get_type(*candidate).unqualified().format(symbols)
                                == symbols.get_type(source).unqualified().format(symbols)
                        })
                    {
                        config.submit_error(CompileError::IllegalUse(IllegalUseError::InvalidUnion { reason: "Initializer type is not a union candidate; use an explicit cast if necessary".into() }), span);
                        return None;
                    }
                }
            }
        }

        // Typed unit constructors must validate fields before normalization.
        if let Some(owner) = ty {
            if let CompileType::Unit(unit) = symbols.get_type(owner).unqualified() {
                if unit.variant.is_none() {
                    let members: Vec<_> = unit
                        .members
                        .iter()
                        .map(|member| member.member_type)
                        .collect();
                    for (value, member) in values.iter().zip(members) {
                        let float_field = matches!(symbols.get_type(member).unqualified(), CompileType::Base(base)
                            if base.data_type() == crate::ast::types::base_type::DataType::Float);
                        if float_field
                            && !crate::TypeInfer::new(config, symbols).check(
                                value,
                                member,
                                crate::infer::CheckMode::Initialization,
                                span,
                            )
                        {
                            return None;
                        }
                    }
                }
            }
        }

        Some(InitialList::List { onwer: ty, values })
    }

    pub(in crate::ast) fn resolve_array(
        config: &mut Config,
        values: Vec<Spanned<TempExpr>>,
        span: crate::parser::out::Span,
        symbols: &mut dyn Resolution,
        context: Option<&crate::ast::symbols::StatementContext>,
    ) -> Option<InitialList> {
        let values = values
            .into_iter()
            .map(|value| {
                let expr = Expression::new(config, value, symbols, context);
                expr
            })
            .collect::<Vec<_>>();

        let ty = if let Some(first) = values.first() {
            let element_type = first
                .type_inference(config, symbols)
                .with_immutability(false, symbols);
            if element_type.is_empty() {
                TypeIndex::empty()
            } else {
                let list = ListType::new(element_type, values.len());
                let name = list.format(symbols);
                symbols
                    .local_mut()
                    .types
                    .insert(name, CompileType::List(list))
            }
        } else {
            config.submit_error(CompileError::Resolve(ResolveError::MissingType), span);
            TypeIndex::empty()
        };

        Some(InitialList::Array { ty, values })
    }
}

//! Concrete bindings, type interning and diagnostics for the expression visitor.
use super::route::resolve_call_expression;
use super::*;
impl crate::Host<TypeIndex, ResolvedOperand> for ExpressionHost<'_> {
    fn poisoned(&self) -> bool {
        self.config.is_poisoned()
    }
    fn expected(&mut self, expr: &crate::Node<'_>, target: TypeIndex) -> Option<TypeIndex> {
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        // An open parameter such as Pair<K, V> still identifies the aggregate
        // template. Its fields can supply the missing arguments immediately.
        if target.is_empty() || (!expr.is_init() && target.is_generic(symbols)) {
            return None;
        }
        let target = match symbols.get_type(target).unqualified(symbols) {
            crate::ast::types::CompileType::Unit(unit) if unit.variant.is_some() => {
                aggregate::union_target(
                    config,
                    expr,
                    &unit.variant.as_ref().unwrap().candidates,
                    symbols,
                )
                .unwrap_or(target)
            }
            _ => target,
        };
        Some(target)
    }
    fn list(&self, ty: TypeIndex) -> bool {
        matches!(
            self.symbols.get_type(ty).unqualified(self.symbols),
            crate::ast::types::CompileType::List(_)
        )
    }
    fn group(&self, value: ResolvedOperand, span: Span) -> ResolvedOperand {
        let mut operand = value;
        if let Some(source) = &mut operand.source {
            source.set_span(span);
        }
        operand
    }
    fn control(
        &mut self,
        stmt: crate::Control<'_>,
        span: Span,
        target: Option<TypeIndex>,
    ) -> Result<ResolvedOperand, ElirError> {
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        let context = self.context;
        control::resolve_control(config, stmt, span, target, symbols, context)
    }
    fn propagate(
        &mut self,
        value: crate::Input<'_>,
        span: Span,
    ) -> Result<ResolvedOperand, ElirError> {
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        let context = self.context;
        control::conditional_return(config, value, span, symbols, context)
    }
    fn unary(
        &mut self,
        op: Operator,
        input: ResolvedOperand,
        input_span: Span,
        access: Access<'_>,
        span: Span,
    ) -> Result<ResolvedOperand, ElirError> {
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        let context = self.context;
        let mut input = input;
        if op == Operator::Dereference && overload::unit(input.ty, symbols) {
            input = overload::deref_ref(config, input, input_span, access, symbols, context)?;
        }
        validate_unary(
            &op,
            input.ty,
            input.is_writable(symbols),
            input.initializer,
            symbols,
        )
        .map_err(|error| illegal(config, error, span))?;
        if op == Operator::MutOf {
            input.require_mutable_binding(context);
        } else if op == Operator::Dereference {
            input.shared_read(context);
        }
        let inferred = operator_type(&op, input.ty, symbols);
        let writable = matches!(inferred.category, ValueCategory::Place { mutable: true });
        let ty = inferred.ty;
        let result = input.unary(op, input_span, span, ty, writable)?;
        crate::ast::semantic::value(config, symbols, span, ty, "variable", None);
        Ok(result)
    }
    fn index(
        &mut self,
        base: ResolvedOperand,
        base_span: Span,
        index: ResolvedOperand,
        index_span: Span,
        span: Span,
    ) -> Result<ResolvedOperand, ElirError> {
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        let context = self.context;
        let mut index = index;
        if overload::unit(base.ty, symbols) {
            return overload::resolve(
                config,
                (base, base_span),
                &Operator::Index,
                (index, index_span),
                span,
                symbols,
                context,
            );
        }
        let projection = index_projection(base.ty, index.ty, base.is_writable(symbols), symbols)
            .ok_or_else(|| illegal(config, IllegalUseError::InvalidIndexAccess, span))?;
        if !projection.through_ref
            && let Some(recipe) = index.constant.as_ref().filter(|recipe| recipe.is_inline())
            && let Some(literal) = recipe.clone().scalar(config, symbols)
        {
            index = scalar_constant(literal, index_span);
        }
        if config.is_poisoned() {
            return Err(ElirError { span: index_span });
        }
        let result = base.index(base_span, index, index_span, span, projection, context)?;
        crate::ast::semantic::value(config, symbols, span, projection.ty, "variable", None);
        Ok(result)
    }
    fn binary(
        &mut self,
        operands: Vec<crate::Input<'_>>,
        operators: Vec<Operator>,
        span: Span,
    ) -> Result<ResolvedOperand, ElirError> {
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        let context = self.context;
        binary::resolve_binary(config, operands, operators, span, symbols, context, None)
    }
    fn member(
        &mut self,
        base: ResolvedOperand,
        base_span: Span,
        access: Access<'_>,
        name: &str,
        name_span: Span,
        indirect: bool,
        span: Span,
    ) -> Result<ResolvedOperand, ElirError> {
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        let context = self.context;
        let mut base = base;
        if indirect && overload::unit(base.ty, symbols) {
            base = overload::deref_ref(config, base, base_span, access, symbols, context)?;
        }
        project_member(
            config, base, base_span, name, name_span, indirect, span, symbols, context,
        )
    }
    fn init(
        &mut self,
        name: Option<Spanned<TempType>>,
        target: Option<TypeIndex>,
        values: Vec<crate::Input<'_>>,
        span: Span,
    ) -> Result<ResolvedOperand, ElirError> {
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        let context = self.context;
        aggregate::initializer(config, name, target, values, span, symbols, context)
    }
    fn array(
        &mut self,
        values: Vec<crate::Input<'_>>,
        target: Option<TypeIndex>,
        span: Span,
    ) -> Result<ResolvedOperand, ElirError> {
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        let context = self.context;
        match target {
            Some(t) => aggregate::declared_array(config, t, values, span, symbols, context),
            None => aggregate::array(config, values, span, symbols, context),
        }
    }
    fn call<'a>(
        &mut self,
        callee: crate::Callee<'a>,
        args: Vec<crate::Input<'a>>,
        target: Option<TypeIndex>,
        span: Span,
    ) -> Result<ResolvedOperand, ElirError> {
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        let context = self.context;
        resolve_call_expression(config, callee, args, target, span, symbols, context)
    }
    fn string_literal(&mut self, value: String, span: Span) -> Result<ResolvedOperand, ElirError> {
        let ty = self.symbols.local_type("str").expect("native str type");
        crate::ast::semantic::value(self.config, self.symbols, span, ty, "variable", None);
        Ok(ResolvedOperand::string(ty, value, span))
    }
    fn literal(
        &mut self,
        kind: TempLiteralKind,
        text: String,
        span: Span,
    ) -> Result<ResolvedOperand, ElirError> {
        let literal = crate::ast::operand::literal((kind, text), self.symbols);
        crate::ast::semantic::value(self.config, self.symbols, span, literal.ty, "number", None);
        let ty = literal.ty.with_immutability(true, self.symbols);
        Ok(ResolvedOperand::immediate(
            ty,
            ConstantData::Scalar(literal),
            span,
            false,
        ))
    }
    fn local(&mut self, slot: &crate::Slot<'_>, span: Span) -> Result<ResolvedOperand, ElirError> {
        // A loop item or union payload belongs to the active arm. Its type
        // may differ between arms even when the lexical slot is shared.
        let Some(binding) = slot
            .binding
            .get()
            .or_else(|| self.context?.lookup(slot.name))
        else {
            return self.path(
                TempPath {
                    segments: vec![slot.name.to_owned()],
                },
                span,
            );
        };
        if binding.is_poisoned() {
            self.config.propagate_poison();
            return Err(ElirError { span });
        }
        binding.usage.increment();
        Ok(binding_input(
            self.config,
            self.symbols,
            self.context,
            binding,
            false,
            span,
        ))
    }
    fn path(&mut self, path: TempPath, span: Span) -> Result<ResolvedOperand, ElirError> {
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        let context = self.context;
        Ok(match path {
            path if path.segments.len() == 1
                && config.const_arguments().contains_key(&path.segments[0]) =>
            {
                let (ty, data) = config.const_arguments()[&path.segments[0]].clone();
                ResolvedOperand::immediate(ty, data, span, false)
            }
            path if path.segments.len() == 1
                || matches!(
                    symbols.resolve_path(config, &path, context),
                    Some(crate::ast::symbols::PathSymbol::Variable(_))
                ) =>
            {
                let variable =
                    crate::ast::symbols::resolver::variable(config, &path, symbols, context, span)
                        .map_err(|()| ElirError { span })?;
                let global = symbols.current_symbols().owns_global(&variable)
                    || symbols
                        .declaration_file(&variable.name)
                        .is_some_and(|owner| symbols.symbols_in(owner).owns_global(&variable));
                if global
                    && !variable.is_constant()
                    && context.is_some_and(|ctx| {
                        let EnumBool::False(id) = *ctx.belong() else {
                            return false;
                        };
                        !id.is_empty() && symbols.get_function_regular(id).constant
                    })
                {
                    return Err(illegal(
                        config,
                        IllegalUseError::ConstantEvaluation {
                            reason: "const functions cannot access global val bindings".into(),
                        },
                        span,
                    ));
                }
                binding_input(config, symbols, context, &variable, global, span)
            }
            path => {
                let (ty, mut value) =
                    crate::ast::symbols::resolver::enum_constant(config, &path, symbols, span)
                        .ok_or(ElirError { span })?;
                crate::ast::semantic::value(config, symbols, span, ty, "enumMember", None);
                if let ConstantData::Scalar(literal) = &mut value {
                    literal.ty = ty;
                }
                let initializer = !matches!(value, ConstantData::Scalar(_));
                ResolvedOperand::immediate(ty, value, span, initializer)
            }
        })
    }
    fn require(
        &mut self,
        value: ResolvedOperand,
        requirement: TempPath,
        allow_reference: bool,
        span: Span,
    ) -> Result<ResolvedOperand, ElirError> {
        value.shared_read(self.context);
        let ok = crate::ast::constraints::probe(
            self.config,
            self.symbols,
            &requirement,
            value.ty,
            allow_reference,
            span,
        )
        .ok_or(ElirError { span })?;
        Ok(boolean_constant(ok, span, self.symbols))
    }
    fn contains(
        &mut self,
        left: TempPath,
        right: TempPath,
        span: Span,
    ) -> Result<ResolvedOperand, ElirError> {
        let ok = crate::ast::constraints::contains(self.config, self.symbols, &left, &right, span)
            .ok_or(ElirError { span })?;
        Ok(boolean_constant(ok, span, self.symbols))
    }
    fn macro_literal(
        &mut self,
        target: Spanned<TempType>,
        literal: crate::Input<'_>,
        check_only: bool,
        span: Span,
    ) -> Result<ResolvedOperand, ElirError> {
        let config = &mut *self.config;
        let symbols = &mut *self.symbols;
        let context = self.context;
        let target = crate::ast::types::resolve_type(
            config,
            target,
            symbols,
            context.map(|ctx| ctx as &dyn crate::ast::types::TypeContext),
        )
        .ok_or(ElirError { span })?;
        let mut probe = config.clone();
        probe.set_semantic_index(None);
        let checking = if check_only { &mut probe } else { config };
        let resolved = resolve_as(checking, literal, target, symbols, context).and_then(|value| {
            let initializer = value.initializer;
            let (input, recipe) = prepare(checking, value, target, span, symbols)?;
            let constant = recipe
                .and_then(|recipe| recipe.materialize(checking, symbols))
                .ok_or(ElirError { span })?;
            let mut operand = ResolvedOperand::value(input.source, target);
            operand.constant = Some(ConstantValue::Immediate(constant));
            operand.initializer = initializer;
            Ok(operand)
        });
        if check_only {
            Ok(boolean_constant(resolved.is_ok(), span, symbols))
        } else {
            resolved.map_err(|error| {
                if checking.is_poisoned() {
                    return error;
                }
                let reason = "std::meta::insert requires a literal compatible with the target type";
                illegal(
                    checking,
                    IllegalUseError::ConstantEvaluation {
                        reason: reason.into(),
                    },
                    span,
                )
            })
        }
    }
    fn auto_call(
        &mut self,
        value: crate::Input<'_>,
        method: String,
        argument_owner: Option<usize>,
        span: Span,
    ) -> Result<ResolvedOperand, ElirError> {
        interface::auto_call(
            self.config,
            value,
            &method,
            argument_owner.map(crate::ast::config::FileId::from_target),
            span,
            self.symbols,
            self.context,
        )
    }
    fn invalid(&mut self, reason: crate::Invalid, span: Span) -> ElirError {
        illegal(
            self.config,
            match reason {
                crate::Invalid::String => IllegalUseError::InvalidStringLiteral,
                crate::Invalid::UnexpandedMacro => IllegalUseError::MacroExpansionRequired,
            },
            span,
        )
    }
}

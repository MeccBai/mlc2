use super::check::{MemberAccessError, index_projection, member_projection, validate_unary};
use super::{ConstantData, EirError, ExprResult, OperandInput, OperandSource};
use crate::ast::{
    Config, TypeIndex,
    operand::ConstValue,
    symbols::{EnumBool, Resolution, StatementContext},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::{
    constant_eval::ConstantValue,
    infer::{ValueCategory, operator_type},
};
use mlc_syntax::operators::Operator;

mod aggregate;
mod atomic;
mod expand;
pub(in crate::ast) use aggregate::{declared_array, prepare, prepare_binding};
mod binary;
mod builtin;
pub(in crate::ast) mod call;
pub(in crate::ast) mod control;
mod dispatch;
pub(in crate::ast) mod environment;
mod interface;
mod overload;
use crate::parser::out::{Span, Spanned, TempExpr, TempLiteralKind, TempType};
pub(in crate::ast) use interface::infer_instance as infer_interface;
pub(crate) use overload::call_target;

pub(in crate::ast) fn evaluate(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<OperandInput, EirError> {
    build(config, expr, symbols, context, false).map(|(input, _)| input)
}

pub(in crate::ast) fn condition(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<(OperandInput, crate::ast::statement::BranchRecipe), EirError> {
    build(config, expr, symbols, context, true)
}

#[derive(Clone)]
pub(in crate::ast) struct ResolvedOperand {
    source: Option<OperandSource>,
    pub(in crate::ast) ty: TypeIndex,
    writable: bool,
    initializer: bool,
    pub(in crate::ast) constant: Option<ConstantValue>,
}

impl ResolvedOperand {
    fn value(source: OperandSource, ty: TypeIndex) -> Self {
        Self {
            source: Some(source),
            ty,
            writable: false,
            initializer: false,
            constant: None,
        }
    }

    fn passed_to(
        &self,
        target: TypeIndex,
        symbols: &dyn Resolution,
        context: Option<&StatementContext>,
    ) {
        if let crate::ast::types::CompileType::Ref(reference) =
            symbols.get_type(target).unqualified(symbols)
            && !reference.mut_base
            && !reference.ownership
        {
            self.shared_read(context);
        }
    }

    fn shared_read(&self, context: Option<&StatementContext>) {
        if let Some(OperandSource::Result {
            value: ExprResult::Variable { id, .. },
            ..
        }) = &self.source
            && let Some(binding) = context.and_then(|frame| frame.lookup(&id.name))
            && binding.declaration_span == id.declaration
        {
            binding.usage.shared_read();
        }
    }

    // Fields and array elements require their owner to be writable. A
    // dereference writes the pointee, not the binding holding the reference.
    fn require_mutable_binding(&self, context: Option<&StatementContext>) {
        let Some(mut source) = self.source.as_ref() else {
            return;
        };
        let mut indirect = false;
        loop {
            match source {
                OperandSource::Deref { source: base, .. }
                | OperandSource::Member {
                    base,
                    through_ref: true,
                    ..
                }
                | OperandSource::Index {
                    base,
                    through_ref: true,
                    ..
                } => {
                    indirect = true;
                    source = base;
                }
                OperandSource::Member {
                    base,
                    through_ref: false,
                    ..
                }
                | OperandSource::Index {
                    base,
                    through_ref: false,
                    ..
                } => source = base,
                OperandSource::Result {
                    value: ExprResult::Variable { id, .. },
                    ..
                } => {
                    if let Some(binding) = context.and_then(|frame| frame.lookup(&id.name))
                        && binding.declaration_span == id.declaration
                    {
                        if indirect {
                            binding.usage.require_mut_ref();
                        } else {
                            binding.usage.require_mutable();
                        }
                    }
                    return;
                }
                _ => return,
            }
        }
    }

    fn is_writable(&self, symbols: &dyn Resolution) -> bool {
        self.writable
            && !(self.ty.is_immutable(symbols)
                && matches!(
                    symbols.get_type(self.ty).unqualified(symbols),
                    crate::ast::types::CompileType::Str
                ))
    }

    pub(in crate::ast) fn into_constant(
        self,
        config: &mut Config,
        symbols: &dyn Resolution,
    ) -> Option<ConstantData> {
        self.constant?.materialize(config, symbols)
    }

    pub(in crate::ast) fn has_constant_recipe(&self) -> bool {
        self.constant.is_some()
    }

    pub(in crate::ast) fn take_constant(
        &mut self,
        config: &mut Config,
        symbols: &dyn Resolution,
    ) -> Option<ConstantData> {
        self.constant.take()?.materialize(config, symbols)
    }

    pub(in crate::ast) fn is_binding_reference(&self) -> bool {
        matches!(
            &self.source,
            Some(OperandSource::Result {
                value: ExprResult::Variable { .. } | ExprResult::Global { .. },
                ..
            })
        )
    }

    pub(in crate::ast) fn into_input(self, span: Span) -> Result<OperandInput, EirError> {
        Ok(OperandInput {
            source: self.source.ok_or(EirError { span })?,
            target: None,
            transfer: None,
        })
    }
}

fn build(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
    require_bool: bool,
) -> Result<(OperandInput, crate::ast::statement::BranchRecipe), EirError> {
    let span = expr.1;
    let mut operand = resolve(config, expr, symbols, context)?;
    if require_bool && !matches!(operand.source, Some(OperandSource::Todo { .. })) {
        let boolean = symbols.get_base(crate::ast::types::base_type::DataType::Boolean, 1, false);
        if operand.ty.is_empty() || !operand.ty.type_check(false, &boolean, symbols) {
            return Err(illegal(
                config,
                IllegalUseError::ExpressionMustConditional,
                span,
            ));
        }
    }
    let recipe = crate::ast::statement::BranchRecipe(operand.constant.take());
    Ok((operand.into_input(span)?, recipe))
}

#[derive(Clone, Copy)]
enum Access<'a> {
    Read,
    Write,
    Method(&'a str),
    Call,
    Field(&'a str, &'a Access<'a>),
    Element(&'a Access<'a>),
}

impl Access<'_> {
    fn through_field<'a>(&'a self, field: &'a str) -> Access<'a> {
        match self {
            Self::Read | Self::Write => *self,
            _ => Access::Field(field, self),
        }
    }

    fn through_element(&self) -> Access<'_> {
        match self {
            Self::Read | Self::Write => *self,
            _ => Access::Element(self),
        }
    }
}

pub(in crate::ast) fn resolve(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    resolve_access(config, expr, Access::Read, symbols, context)
}

fn resolve_access(
    config: &mut Config,
    (expr, span): Spanned<TempExpr>,
    access: Access<'_>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    if config.is_poisoned() {
        return Err(EirError { span });
    }
    Ok(match expr {
        TempExpr::Control(stmt) => {
            return control::resolve_control(config, *stmt, span, None, symbols, context);
        }
        TempExpr::Literal {
            kind: TempLiteralKind::String,
            text,
        } => {
            let Some(value) = mlc_syntax::string_literal::decode(&text) else {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::InvalidStringLiteral),
                    span,
                );
                return Err(EirError { span });
            };
            let ty = symbols.local_type("str").expect("native str type");
            crate::ast::semantic::value(config, symbols, span, ty, "variable", None);
            let constant = ConstantValue::Immediate(ConstantData::String(value.clone()));
            let mut operand = ResolvedOperand::value(
                OperandSource::String {
                    value,
                    expected: None,
                    span,
                },
                ty,
            );
            operand.initializer = true;
            operand.constant = Some(constant);
            operand
        }
        TempExpr::Literal { kind, text } => {
            let literal = ConstValue::new((kind, text), symbols);
            crate::ast::semantic::value(config, symbols, span, literal.ty, "number", None);
            let ty = literal.ty.with_immutability(true, symbols);
            let constant = ConstantValue::Immediate(ConstantData::Scalar(literal.clone()));
            let mut operand = ResolvedOperand::value(
                OperandSource::Result {
                    value: ExprResult::Const { literal, span },
                    span,
                },
                ty,
            );
            operand.constant = Some(constant);
            operand
        }
        TempExpr::Path(path)
            if path.segments.len() == 1
                && config.const_arguments.contains_key(&path.segments[0]) =>
        {
            let (ty, data) = config.const_arguments[&path.segments[0]].clone();
            let value = match &data {
                ConstantData::Scalar(literal) => ExprResult::Const {
                    literal: literal.clone(),
                    span,
                },
                _ => ExprResult::ConstantData {
                    value: data.clone(),
                    span,
                },
            };
            let mut operand = ResolvedOperand::value(OperandSource::Result { value, span }, ty);
            operand.constant = Some(ConstantValue::Immediate(data));
            operand
        }
        TempExpr::Path(path)
            if path.segments.len() == 1
                || matches!(
                    symbols.resolve_path(config, &path, context),
                    Some(crate::ast::symbols::PathSymbol::Variable(_))
                ) =>
        {
            let variable =
                crate::ast::symbols::resolver::variable(config, &path, symbols, context, span)
                    .map_err(|()| EirError { span })?;
            let global = symbols.local().owns_global(&variable)
                || symbols
                    .declaration_file(&variable.name)
                    .is_some_and(|owner| symbols.table(owner).owns_global(&variable));
            if global && !variable.is_constant() && context.is_some_and(|context| {
                matches!(*context.belong(), EnumBool::False(index) if !index.is_empty() && symbols.get_function_regular(index).constant)
            }) {
                config.submit_error(CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                    reason: "const functions cannot access global val bindings".into(),
                }), span);
                return Err(EirError { span });
            }
            let declaration = variable.declaration_span;
            let kind = if context.is_some_and(|context| context.is_parameter(&variable.name)) {
                "parameter"
            } else {
                "variable"
            };
            crate::ast::semantic::value(
                config,
                symbols,
                span,
                variable.var_type,
                kind,
                Some(declaration),
            );
            let id = variable.as_ref().into();
            let value = if global {
                ExprResult::Global { id, span }
            } else {
                ExprResult::Variable { id, span }
            };
            ResolvedOperand {
                source: Some(OperandSource::Result { value, span }),
                ty: variable.var_type,
                writable: !variable.var_type.is_immutable(symbols),
                initializer: false,
                constant: variable
                    .constant_value()
                    .cloned()
                    .map(ConstantValue::Immediate)
                    .or_else(|| {
                        (variable.is_constant()
                            && ((config.ctfe_worker && !global) || config.semantic.is_some()))
                        .then_some(ConstantValue::Deferred)
                    }),
            }
        }
        TempExpr::Path(path) => {
            let (ty, mut value) =
                crate::ast::symbols::resolver::enum_constant(config, &path, symbols, span)
                    .ok_or(EirError { span })?;
            crate::ast::semantic::value(config, symbols, span, ty, "enumMember", None);
            if let ConstantData::Scalar(literal) = &mut value {
                literal.ty = ty;
            }
            let initializer = !matches!(value, ConstantData::Scalar(_));
            let constant = Some(ConstantValue::Immediate(value.clone()));
            let value = match value {
                ConstantData::Scalar(literal) => ExprResult::Const { literal, span },
                value => ExprResult::ConstantData { value, span },
            };
            ResolvedOperand {
                source: Some(OperandSource::Result { value, span }),
                ty,
                writable: false,
                initializer,
                constant,
            }
        }
        TempExpr::Group(inner) => {
            let mut operand = resolve_access(config, *inner, access, symbols, context)?;
            if let Some(source) = &mut operand.source {
                source.set_span(span);
            }
            operand
        }
        TempExpr::Unary {
            op: Operator::ConditionalReturn,
            value,
        } => {
            return control::conditional_return(config, *value, span, symbols, context);
        }
        TempExpr::Unary { op, value } => {
            let input_span = value.1;
            let inner_access = if op == Operator::MutOf {
                Access::Write
            } else {
                Access::Read
            };
            let mut input = resolve_access(config, *value, inner_access, symbols, context)?;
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
            let constant = match op {
                Operator::Negate => input
                    .constant
                    .take()
                    .map(|value| ConstantValue::Negated(Box::new(value))),
                Operator::LogicalNot if input.has_constant_recipe() => {
                    Some(ConstantValue::Deferred)
                }
                _ => None,
            };
            let input = Box::new(input.into_input(input_span)?.source);
            let writable = matches!(inferred.category, ValueCategory::Place { mutable: true });
            let ty = inferred.ty;
            let source = if op == Operator::Dereference {
                OperandSource::Deref {
                    source: input,
                    pointee: ty,
                    writable,
                    span,
                }
            } else {
                OperandSource::Unary {
                    op,
                    input,
                    ty,
                    span,
                }
            };
            crate::ast::semantic::value(config, symbols, span, ty, "variable", None);
            ResolvedOperand {
                source: Some(source),
                ty,
                writable,
                initializer: false,
                constant,
            }
        }
        TempExpr::Binary {
            mut operands,
            operators,
        } if operators == [Operator::Index] && operands.len() == 2 => {
            let index = operands.pop().expect("index expression");
            let index_span = index.1;
            let mut index = resolve(config, index, symbols, context)?;
            let base = operands.pop().expect("indexed expression");
            let base_span = base.1;
            let mut base =
                resolve_access(config, base, access.through_element(), symbols, context)?;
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
            let projection =
                index_projection(base.ty, index.ty, base.is_writable(symbols), symbols)
                    .ok_or_else(|| illegal(config, IllegalUseError::InvalidIndexAccess, span))?;
            if !projection.through_ref
                && let Some(recipe) = index.constant.as_ref().filter(|recipe| recipe.is_inline())
                && let Some(literal) = recipe.clone().scalar(config, symbols)
            {
                index = scalar_constant(literal, index_span);
            }
            if config.is_poisoned() {
                return Err(EirError { span: index_span });
            }
            let constant = if projection.through_ref {
                base.shared_read(context);
                None
            } else {
                base.constant
                    .take()
                    .zip(index.constant.take())
                    .map(|(base, index)| {
                        ConstantValue::Index(Box::new(base), Box::new(index), index_span)
                    })
            };
            let source = OperandSource::Index {
                base: Box::new(base.into_input(base_span)?.source),
                index: Box::new(index.into_input(index_span)?),
                owner: projection.owner,
                element_type: projection.ty,
                through_ref: projection.through_ref,
                writable: projection.writable,
                span,
            };
            crate::ast::semantic::value(config, symbols, span, projection.ty, "variable", None);
            ResolvedOperand {
                source: Some(source),
                ty: projection.ty,
                writable: projection.writable,
                initializer: false,
                constant,
            }
        }
        TempExpr::Binary {
            operands,
            operators,
        } => binary::resolve_binary(config, operands, operators, span, symbols, context, None)?,
        TempExpr::Member {
            base,
            name,
            indirect,
            name_span,
            ..
        } => {
            let base_span = base.1;
            let access = access.through_field(&name);
            let mut base = resolve_access(
                config,
                *base,
                if indirect { Access::Read } else { access },
                symbols,
                context,
            )?;
            if indirect && overload::unit(base.ty, symbols) {
                base = overload::deref_ref(config, base, base_span, access, symbols, context)?;
            }
            project_member(
                config, base, base_span, &name, name_span, indirect, span, symbols, context,
            )?
        }
        TempExpr::Init { target, values } => {
            aggregate::initializer(config, target, None, values, span, symbols, context)?
        }
        TempExpr::Array(values) => aggregate::array(config, values, span, symbols, context)?,
        TempExpr::Call { callee, args } => {
            return resolve_call_expression(config, callee, args, None, span, symbols, context);
        }
        TempExpr::MacroRequire {
            value,
            requirement,
            allow_reference,
        } => {
            let value = resolve(config, *value, symbols, context)?;
            let Some(index) =
                crate::ast::generic::GenericRequire::find(config, &requirement, symbols)
            else {
                config.submit_error(
                    CompileError::Resolve(
                        crate::diagnostic::error::ResolveError::UnknownConstraint,
                    ),
                    span,
                );
                return Err(EirError { span });
            };
            if value.ty.is_empty() {
                return Err(illegal(config, IllegalUseError::CannotInferType, span));
            }
            boolean_constant(
                index.matches_with_reference(value.ty, symbols, allow_reference),
                span,
                symbols,
            )
        }
        TempExpr::MacroContain { left, right } => {
            use crate::ast::generic::GenericRequire;
            let (Some(left), Some(right)) = (
                GenericRequire::find(config, &left, symbols),
                GenericRequire::find(config, &right, symbols),
            ) else {
                return Err(illegal(
                    config,
                    IllegalUseError::ConstantEvaluation {
                        reason: "std::meta::contain expects two declared generic constraints"
                            .into(),
                    },
                    span,
                ));
            };
            boolean_constant(
                symbols
                    .get_generic(left)
                    .contains(symbols.get_generic(right), symbols),
                span,
                symbols,
            )
        }
        TempExpr::MacroCall { .. } | TempExpr::MacroMember { .. } => {
            return Err(illegal(
                config,
                IllegalUseError::MacroExpansionRequired,
                span,
            ));
        }
        TempExpr::MacroLiteral {
            target,
            literal,
            check_only,
        } => {
            let target = crate::ast::types::resolve_type(
                config,
                *target,
                symbols,
                context.map(|ctx| ctx as &dyn crate::ast::types::TypeContext),
            )
            .ok_or(EirError { span })?;
            let mut probe = config.clone();
            probe.semantic = None;
            let checking = if check_only { &mut probe } else { config };
            let resolved =
                resolve_as(checking, *literal, target, symbols, context).and_then(|value| {
                    let initializer = value.initializer;
                    let (input, recipe) = prepare(checking, value, target, span, symbols)?;
                    let constant = recipe
                        .and_then(|recipe| recipe.materialize(checking, symbols))
                        .ok_or(EirError { span })?;
                    let mut operand = ResolvedOperand::value(input.source, target);
                    operand.constant = Some(ConstantValue::Immediate(constant));
                    operand.initializer = initializer;
                    Ok(operand)
                });
            if check_only {
                boolean_constant(resolved.is_ok(), span, symbols)
            } else {
                resolved.map_err(|error| {
                    if !checking.is_poisoned() {
                        return illegal(checking, IllegalUseError::ConstantEvaluation {
                            reason: "std::meta::insert requires a literal compatible with the target type".into(),
                        }, span);
                    }
                    error
                })?
            }
        }
        TempExpr::MacroAutoCall {
            value,
            method,
            argument_owner,
        } => interface::auto_call(
            config,
            *value,
            &method,
            argument_owner.map(crate::ast::config::FileId::from_target),
            span,
            symbols,
            context,
        )?,
    })
}

fn is_receiver(value: &ResolvedOperand, context: Option<&StatementContext>) -> bool {
    matches!(&value.source, Some(OperandSource::Result { value: ExprResult::Variable { id, .. }, .. }) if id.name == "self" && context.is_some_and(|context| context.lookup("self").is_some()))
}

fn project_member(
    config: &mut Config,
    mut base: ResolvedOperand,
    base_span: Span,
    name: &str,
    name_span: Span,
    indirect: bool,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let receiver = is_receiver(&base, context);
    let (field, projection) =
        member_projection(base.ty, base.writable, name, indirect, receiver, symbols).map_err(
            |error| {
                illegal(
                    config,
                    IllegalUseError::MemberAccessViolation,
                    match error {
                        MemberAccessError::MissingReference => span,
                        MemberAccessError::MissingMember => name_span,
                    },
                )
            },
        )?;
    let constant = if projection.through_ref {
        base.shared_read(context);
        None
    } else {
        base.constant
            .take()
            .map(|base| ConstantValue::Field(Box::new(base), field))
    };
    let source = OperandSource::Member {
        base: Box::new(base.into_input(base_span)?.source),
        owner: projection.owner,
        member_type: projection.ty,
        through_ref: projection.through_ref,
        writable: projection.writable,
        field,
        span,
    };
    crate::ast::semantic::property(config, symbols, span, name, projection);
    Ok(ResolvedOperand {
        source: Some(source),
        ty: projection.ty,
        writable: projection.writable,
        initializer: false,
        constant,
    })
}

fn boolean_constant(value: bool, span: Span, symbols: &mut dyn Resolution) -> ResolvedOperand {
    let ty = symbols.get_base(crate::ast::types::base_type::DataType::Boolean, 1, false);
    scalar_constant(
        ConstValue {
            ty,
            value: value.to_string(),
        },
        span,
    )
}

fn scalar_constant(literal: ConstValue, span: Span) -> ResolvedOperand {
    let ty = literal.ty;
    let mut operand = ResolvedOperand::value(
        OperandSource::Result {
            value: ExprResult::Const {
                literal: literal.clone(),
                span,
            },
            span,
        },
        ty,
    );
    operand.constant = Some(ConstantValue::Immediate(ConstantData::Scalar(literal)));
    operand
}

pub(in crate::ast) fn resolve_as(
    config: &mut Config,
    (expr, span): Spanned<TempExpr>,
    target: TypeIndex,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    // An open parameter such as Pair<K, V> still identifies the aggregate
    // template. Its fields can supply the missing arguments immediately.
    if target.is_empty() || (!matches!(expr, TempExpr::Init { .. }) && target.is_generic(symbols)) {
        return resolve(config, (expr, span), symbols, context);
    }
    let target = match symbols.get_type(target).unqualified(symbols) {
        crate::ast::types::CompileType::Unit(unit) if unit.variant.is_some() => {
            aggregate::union_target(
                config,
                &expr,
                &unit.variant.as_ref().unwrap().candidates,
                symbols,
            )
            .unwrap_or(target)
        }
        _ => target,
    };
    match expr {
        TempExpr::Control(stmt) => {
            control::resolve_control(config, *stmt, span, Some(target), symbols, context)
        }
        TempExpr::Init {
            target: name,
            values,
        } => aggregate::initializer(config, name, Some(target), values, span, symbols, context),
        TempExpr::Array(values)
            if matches!(
                symbols.get_type(target).unqualified(symbols),
                crate::ast::types::CompileType::List(_)
            ) =>
        {
            aggregate::declared_array(config, target, values, span, symbols, context)
        }
        TempExpr::Call { callee, args } => {
            resolve_call_expression(config, callee, args, Some(target), span, symbols, context)
        }
        TempExpr::Group(value) => {
            let mut operand = resolve_as(config, *value, target, symbols, context)?;
            if let Some(source) = &mut operand.source {
                source.set_span(span);
            }
            Ok(operand)
        }
        expr => resolve(config, (expr, span), symbols, context),
    }
}

pub(in crate::ast) fn compound_value(
    config: &mut Config,
    place: &OperandInput,
    target: TypeIndex,
    op: Operator,
    value: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
    span: Span,
) -> Result<OperandInput, EirError> {
    use crate::ast::types::{CompileType, base_type::DataType};
    if overload::unit(target, symbols) {
        let at = value.1;
        let right = resolve(config, value, symbols, context)?;
        let left = ResolvedOperand::value(
            OperandSource::Prepared(Box::new(place.clone()), span),
            target,
        );
        let result = overload::resolve(
            config,
            (left, span),
            &op,
            (right, at),
            span,
            symbols,
            context,
        )?;
        return prepare(config, result, target, span, symbols).map(|(input, _)| input);
    }
    if !matches!(symbols.get_type(target).unqualified(symbols), CompileType::Base(base)
        if matches!(base.data_type(), DataType::Integer | DataType::Float))
    {
        return Err(illegal(config, IllegalUseError::InvalidAssignment, span));
    }
    let at = value.1;
    let right = binary::compound_rhs(config, value, target, symbols, context)?;
    crate::constant_eval::reject_zero_divisor(config, &op, right.constant.as_ref(), at, symbols)?;
    let right = right.into_input(at)?;
    Ok(OperandInput {
        source: OperandSource::Composite {
            operands: vec![place.source.clone(), right.source],
            operators: vec![op],
            span,
        },
        target: Some(target),
        transfer: None,
    })
}

pub(in crate::ast) fn place(
    config: &mut Config,
    target: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
    assignment_span: Span,
) -> Result<(OperandInput, TypeIndex), EirError> {
    let span = target.1;
    let operand = resolve_access(config, target, Access::Write, symbols, context)?;
    if operand.ty.is_empty() || !operand.is_writable(symbols) {
        return Err(illegal(
            config,
            IllegalUseError::InvalidAssignment,
            assignment_span,
        ));
    }
    operand.require_mutable_binding(context);
    let ty = operand.ty;
    Ok((operand.into_input(span)?, ty))
}

fn illegal(config: &mut Config, error: IllegalUseError, span: Span) -> EirError {
    config.submit_error(CompileError::IllegalUse(error), span);
    EirError { span }
}

pub(crate) fn const_arguments(
    config: &mut Config,
    declared: &[super::super::const_generic::ConstParam],
    expected: Vec<TypeIndex>,
    args: Vec<Spanned<TempType>>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Option<super::super::const_generic::ConstArguments> {
    declared
        .iter()
        .zip(expected)
        .zip(args)
        .map(|((param, ty), (argument, span))| {
            let expr = match argument {
                TempType::ConstArgument(expr) => *expr,
                TempType::Path(path) => TempExpr::Path(path),
                _ => {
                    super::super::const_generic::invalid(
                        config,
                        "Expected a constant argument",
                        span,
                    );
                    return None;
                }
            };
            let operand = resolve_as(config, (expr, span), ty, symbols, context).ok()?;
            let (_, recipe) = prepare(config, operand, ty, span, symbols).ok()?;
            let value = recipe.and_then(|recipe| recipe.materialize(config, symbols));
            match value {
                Some(value) => Some((param.name.clone(), (ty, value))),
                None => {
                    super::super::const_generic::invalid(
                        config,
                        "Generic constant argument must be known at compile time",
                        span,
                    );
                    None
                }
            }
        })
        .collect()
}

fn resolve_call_expression(
    config: &mut Config,
    callee: crate::parser::out::TempCallee,
    args: Vec<Spanned<TempExpr>>,
    expected: Option<TypeIndex>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let args = expand::list(config, args, symbols, context)?;
    if let crate::parser::out::TempCallee::Associated { owner, name } = callee {
        return interface::associated(config, owner, &name, args, span, symbols, context);
    }
    if let crate::parser::out::TempCallee::Expr(callee) = &callee
        && let TempExpr::Member {
            generics,
            base,
            name,
            name_span,
            indirect,
        } = &callee.0
    {
        return interface::member(
            config,
            (**base).clone(),
            name,
            *name_span,
            *indirect,
            generics.clone(),
            args,
            callee.1,
            span,
            symbols,
            context,
        );
    }
    if let crate::parser::out::TempCallee::Expr(callee) = &callee
        && let TempExpr::Path(path) = &callee.0
        && let Some((kind, bits, signed, value)) =
            crate::ast::builtins::numeric_constant(&path.segments)
    {
        if !args.is_empty() {
            return Err(illegal(
                config,
                IllegalUseError::ArgumentCountMismatch,
                span,
            ));
        }
        let ty = symbols.get_base(kind, bits, signed);
        return Ok(scalar_constant(ConstValue { ty, value }, span));
    }
    let path = match &callee {
        crate::parser::out::TempCallee::Expr(expr) => match &expr.0 {
            TempExpr::Path(path) => Some((path, None, expr.1.start > span.start)),
            _ => None,
        },
        crate::parser::out::TempCallee::GenericPath { path, args } => {
            Some((path, Some(args.as_slice()), false))
        }
        _ => None,
    };
    if let Some((path, explicit, pipeline)) = path {
        let types = explicit.unwrap_or_default();
        if path.segments == ["function_get"] {
            return builtin::function_address(config, types.to_vec(), args, span, symbols, context);
        }
        if path.segments == ["function_call"] {
            if explicit.is_some() {
                return Err(illegal(config, IllegalUseError::GenericCountMismatch, span));
            }
            return call::indirect(config, args, pipeline, span, symbols, context);
        }
        if explicit.is_some() && crate::ast::builtins::numeric_constant(&path.segments).is_some() {
            return Err(illegal(config, IllegalUseError::GenericCountMismatch, span));
        }
        if let Some((index, definition)) =
            builtin::definition(config, path, explicit.is_some(), symbols, context)
        {
            return builtin::resolve_builtin(
                config,
                index,
                definition,
                types.to_vec(),
                args,
                span,
                symbols,
                context,
            );
        }
    }
    if let Some((path, None, _)) = path
        && let Some(expected) = expected
        && let Some(application) = crate::infer::application(expected, symbols)
        && let Some((name, owner)) = path.segments.split_last()
        && !owner.is_empty()
        && let Some(template) =
            crate::ast::symbols::resolver::generic_unit(config, &owner.join("::"), symbols)
        && application == template
        && matches!(
            symbols.resolve_path(config, path, context),
            None | Some(crate::ast::symbols::PathSymbol::Interface { generic: true, .. })
        )
    {
        return interface::associated_owner(config, expected, name, args, span, symbols, context);
    }
    if let Some((path, explicit, pipeline)) = path
        && let Some(crate::ast::symbols::PathSymbol::Interface { index, generic }) =
            symbols.resolve_path(config, path, context)
        && (generic || explicit.is_none())
    {
        return interface::path_call(
            config,
            index,
            generic,
            explicit.map(<[_]>::to_vec),
            args,
            pipeline,
            span,
            symbols,
            context,
        );
    }
    if let Some(target) = call::target(config, &callee, symbols, context) {
        return call::resolve_call(
            config, target, args, callee, expected, span, symbols, context,
        );
    }
    if path.is_none()
        || path.is_some_and(|(p, _, _)| {
            matches!(
                symbols.resolve_path(config, p, context),
                Some(crate::ast::symbols::PathSymbol::Variable(_))
            )
        })
    {
        let (expr, types) = match callee {
            crate::parser::out::TempCallee::Expr(expr) => (*expr, vec![]),
            crate::parser::out::TempCallee::GenericPath { path, args } => {
                ((TempExpr::Path(path), span), args)
            }
            _ => {
                return Err(illegal(
                    config,
                    IllegalUseError::UnsupportedGenericCall,
                    span,
                ));
            }
        };
        let at = expr.1;
        let value = resolve_access(config, expr, Access::Call, symbols, context)?;
        return call::value(
            config,
            value,
            at,
            types,
            args,
            at.start > span.start,
            span,
            symbols,
            context,
        );
    }
    Err(call::unresolved(
        config,
        path.map(|(path, _, _)| path),
        symbols,
        context,
        span,
    ))
}

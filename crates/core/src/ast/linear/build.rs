use super::check::{MemberAccessError, index_projection, member_projection, validate_unary};
use super::{ConstantData, EirError, EirPlanner, ExprResult, OperandInput, OperandSource};
use crate::ast::{
    Config, TypeIndex,
    expression::{ConstValue, Expression, operator_type, operators::Operator},
    symbols::{EnumBool, Resolution, StatementContext},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::infer::{ValueCategory, constant_value::ConstantValue};

mod aggregate;
pub(in crate::ast) use aggregate::declared_array;
mod binary;
mod call;
use crate::parser::out::{Span, Spanned, TempExpr, TempLiteralKind};

pub(in crate::ast) fn evaluate(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<OperandInput, EirError> {
    build(config, expr, symbols, context, false)
}

pub(in crate::ast) fn condition(
    config: &mut Config,
    expr: Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<OperandInput, EirError> {
    build(config, expr, symbols, context, true)
}

pub(in crate::ast) struct ResolvedOperand {
    source: Option<OperandSource>,
    pub(in crate::ast) ty: TypeIndex,
    writable: bool,
    initializer: bool,
    constant: Option<ConstantValue>,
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

    fn is_writable(&self, symbols: &dyn Resolution) -> bool {
        self.writable
            && !(self.ty.is_immutable(symbols)
                && matches!(
                    symbols.get_type(self.ty).unqualified(),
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
) -> Result<OperandInput, EirError> {
    let span = expr.1;
    let operand = resolve(config, expr, symbols, context)?;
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
    operand.into_input(span)
}

pub(in crate::ast) fn resolve(
    config: &mut Config,
    (expr, span): Spanned<TempExpr>,
    symbols: &mut dyn Resolution,
    context: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    if config.is_poisoned() {
        return Err(EirError { span });
    }
    Ok(match expr {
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
        TempExpr::Path(path) if path.segments.len() == 1 => {
            let variable = crate::ast::expression::creator::lookup::variable(
                config, &path, symbols, context, span,
            )
            .map_err(|()| EirError { span })?;
            let global = symbols.local().owns_global(&variable);
            if global && !variable.constant && context.is_some_and(|context| {
                matches!(*context.belong(), EnumBool::False(index) if !index.is_empty() && symbols.get_function_regular(index).constant)
            }) {
                config.submit_error(CompileError::IllegalUse(IllegalUseError::ConstantEvaluation {
                    reason: "const functions cannot access global var or val bindings".into(),
                }), span);
                return Err(EirError { span });
            }
            let declaration = variable.declaration_span;
            let kind = if declaration.end == 0 {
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
                    .constant_source
                    .clone()
                    .map(ConstantValue::Immediate),
            }
        }
        TempExpr::Path(path) => {
            let (ty, value) = crate::ast::expression::creator::lookup::enum_constant(
                config, &path, symbols, span,
            )
            .ok_or(EirError { span })?;
            crate::ast::semantic::value(config, symbols, span, ty, "enumMember", None);
            let initializer = !matches!(value, ConstantData::Scalar(_));
            let constant = Some(ConstantValue::Immediate(value.clone()));
            let value = match value {
                ConstantData::Scalar(mut literal) => {
                    literal.ty = ty;
                    ExprResult::Const { literal, span }
                }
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
            let mut operand = resolve(config, *inner, symbols, context)?;
            if let Some(source) = &mut operand.source {
                source.set_span(span);
            }
            operand
        }
        TempExpr::Unary { op, value } => {
            let input_span = value.1;
            let mut input = resolve(config, *value, symbols, context)?;
            validate_unary(
                &op,
                input.ty,
                input.is_writable(symbols),
                input.initializer,
                symbols,
            )
            .map_err(|error| illegal(config, error, span))?;
            let inferred = operator_type(&op, input.ty, symbols);
            let constant = match op {
                Operator::Negate => input
                    .constant
                    .take()
                    .map(|value| ConstantValue::Negated(Box::new(value))),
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
            let mut base = resolve(config, base, symbols, context)?;
            let projection =
                index_projection(base.ty, index.ty, base.is_writable(symbols), symbols)
                    .ok_or_else(|| illegal(config, IllegalUseError::InvalidIndexAccess, span))?;
            let constant = if projection.through_ref {
                None
            } else {
                base.constant
                    .take()
                    .zip(index.constant.take())
                    .map(|(base, index)| ConstantValue::Index(Box::new(base), Box::new(index)))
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
        } => binary::resolve_binary(config, operands, operators, span, symbols, context)?,
        TempExpr::Member {
            base,
            name,
            indirect,
            name_span,
        } => {
            let base_span = base.1;
            let mut base = resolve(config, *base, symbols, context)?;
            let receiver = matches!(&base.source, Some(OperandSource::Result { value: ExprResult::Variable { id, .. }, .. })
                if id.name == "self" && context.is_some_and(|context| context.lookup("self").is_some()));
            let (field, projection) =
                member_projection(base.ty, base.writable, &name, indirect, receiver, symbols)
                    .map_err(|error| {
                        illegal(
                            config,
                            IllegalUseError::MemberAccessViolation,
                            match error {
                                MemberAccessError::MissingReference => span,
                                MemberAccessError::MissingMember => name_span,
                            },
                        )
                    })?;
            let constant = if projection.through_ref {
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
            crate::ast::semantic::property(config, symbols, span, &name, projection);
            ResolvedOperand {
                source: Some(source),
                ty: projection.ty,
                writable: projection.writable,
                initializer: false,
                constant,
            }
        }
        TempExpr::Init { target, values } => {
            aggregate::initializer(config, target, values, span, symbols, context)?
        }
        TempExpr::Array(values) => aggregate::array(config, values, span, symbols, context)?,
        TempExpr::Call { callee, args } => {
            if let Some(target) = call::target(config, &callee, symbols, context) {
                return call::resolve_call(config, target, args, callee, span, symbols, context);
            }
            let call = Expression::resolve_call(config, callee, args, span, symbols, context);
            let call = Expression::finish(config, call, span, symbols, context);
            resolve_checked(config, call, symbols, span)?
        }
        expr => {
            let expression = Expression::new(config, (expr, span), symbols, context);
            resolve_checked(config, expression, symbols, span)?
        }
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
    let operand = resolve(config, target, symbols, context)?;
    if operand.ty.is_empty() || !operand.is_writable(symbols) {
        return Err(illegal(
            config,
            IllegalUseError::InvalidAssignment,
            assignment_span,
        ));
    }
    let ty = operand.ty;
    Ok((operand.into_input(span)?, ty))
}

fn illegal(config: &mut Config, error: IllegalUseError, span: Span) -> EirError {
    config.submit_error(CompileError::IllegalUse(error), span);
    EirError { span }
}

fn resolve_checked(
    config: &mut Config,
    expression: Expression,
    symbols: &mut dyn Resolution,
    span: Span,
) -> Result<ResolvedOperand, EirError> {
    if config.is_poisoned() || expression.is_poisoned() {
        return Err(EirError { span });
    }
    let ty = expression.type_inference(config, symbols);
    let writable = crate::TypeInfer::new(config, symbols).assignable_with_type(&expression, ty);
    let initializer = matches!(expression, Expression::InitListE(..));
    let source = EirPlanner::new(symbols)
        .operand(&expression, None)
        .map(|input| input.source);
    let constant = expression
        .is_const(symbols)
        .then(|| ConstantValue::Checked(Box::new(expression)));
    Ok(ResolvedOperand {
        source,
        ty,
        writable,
        initializer,
        constant,
    })
}

pub(in crate::ast) fn checked(
    expression: &Expression,
    symbols: &dyn Resolution,
    target: Option<TypeIndex>,
) -> Result<OperandInput, EirError> {
    EirPlanner::new(symbols)
        .operand(expression, target)
        .ok_or(EirError {
            span: expression.span(),
        })
}

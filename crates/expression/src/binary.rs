//! Infix resolution and the target-directed arithmetic used by compound assignments.
use crate::operand::{OperandModel, ResolvedOperand};
use mlc_core::{CompileType, DataType, Lookup, Model};
use mlc_elir::{ConstantData, ElirError, OperandSource};
use mlc_eval::{ConstantValue, Diagnostics};
use mlc_syntax::{operators::Operator, parser::out::Span};
use mlc_type::infer::{self, Facts, numeric};

type Value<M> = ResolvedOperand<M>;
type ResultOf<M> = Result<Value<M>, ElirError>;
type Inputs<M> = Vec<(Value<M>, Span)>;

pub enum Invalid<T> {
    Unknown,
    Function,
    String,
    Mismatch { target: T, actual: T },
}

/// The host supplies the lexical scope, mutable type interning, and concrete statement lowering.
pub trait Host<M: OperandModel, T: Model<TypeIndex = M::TypeIndex>> {
    fn symbols(&self) -> &M::Symbols<'_>;
    fn resolve(&mut self, config: &mut M::Config, expr: crate::Input<'_>) -> ResultOf<M>;
    fn infix(
        &mut self,
        config: &mut M::Config,
        operands: Inputs<M>,
        operators: &[Operator],
    ) -> ResultOf<M>;
    fn qualify(&mut self, ty: M::TypeIndex, immutable: bool) -> M::TypeIndex;
    fn prepare(
        &self,
        config: &mut M::Config,
        value: Value<M>,
        target: M::TypeIndex,
        span: Span,
    ) -> ResultOf<M>;
    fn invalid(&self, config: &mut M::Config, kind: Invalid<M::TypeIndex>, span: Span);
    fn check_range(
        &self,
        config: &mut M::Config,
        value: i128,
        target: M::TypeIndex,
        span: Span,
    ) -> Result<(), ElirError>;
    fn lower(
        &self,
        config: &mut M::Config,
        sources: Vec<OperandSource<M>>,
        types: Vec<(M::TypeIndex, Span)>,
        operators: Vec<Operator>,
        ty: M::TypeIndex,
        span: Span,
    ) -> OperandSource<M>;
}

pub struct Binary<'a, M: OperandModel, T: Model<TypeIndex = M::TypeIndex>> {
    pub config: &'a mut M::Config,
    pub host: &'a mut dyn Host<M, T>,
}
impl<M: OperandModel, T: Model<TypeIndex = M::TypeIndex>> Binary<'_, M, T>
where
    for<'s> M::Symbols<'s>: Facts<T>,
{
    pub fn resolve(
        &mut self,
        expressions: Vec<crate::Input<'_>>,
        operators: Vec<Operator>,
        span: Span,
        target: Option<M::TypeIndex>,
    ) -> ResultOf<M> {
        let mut operands = Vec::with_capacity(expressions.len());
        for expr in expressions {
            let at = expr.1;
            let value = match target {
                Some(target) => self.compound_inner(expr, target)?,
                None => self.host.resolve(self.config, expr)?,
            };
            operands.push((value, at));
        }
        // Mixed comparisons and overloads must reduce one operator at a time.
        let types = self.host.symbols();
        if (operators.len() > 1 && operators.iter().any(Operator::is_comparison))
            || operands.iter().any(|(v, _)| {
                !T::is_empty(v.ty)
                    && matches!(
                        types.get_type(v.ty).unqualified(types),
                        CompileType::Unit(u) if T::unit(u).variant.is_none()
                    )
            })
        {
            return self.host.infix(self.config, operands, &operators);
        }
        self.native(operands, operators, span, target)
    }

    pub fn native(
        &mut self,
        mut operands: Inputs<M>,
        operators: Vec<Operator>,
        span: Span,
        target: Option<M::TypeIndex>,
    ) -> ResultOf<M> {
        let types = self.host.symbols();
        for (operand, _) in &operands {
            let error = if T::is_empty(operand.ty) || operand.initializer {
                Invalid::Unknown
            } else {
                match types.get_type(operand.ty).unqualified(types) {
                    CompileType::Function(_) => Invalid::Function,
                    CompileType::Str => Invalid::String,
                    CompileType::Ref(_) => Invalid::Unknown,
                    _ => continue,
                }
            };
            self.host.invalid(self.config, error, span);
        }
        if self.config.is_poisoned() {
            return Err(ElirError { span });
        }

        if let Some(target) = target {
            // First fold the entire right-side expression. Intermediate literals
            // need not fit the assignment target when the final result does.
            let recipe = operands
                .iter()
                .map(|(op, _)| op.constant.clone())
                .collect::<Option<Vec<_>>>()
                .map(|values| ConstantValue::<M>::Infix(values, operators.clone()));
            if let Some(literal) = recipe.and_then(|v| v.scalar(self.config, types)) {
                return Ok(Value::scalar_constant(literal, span));
            }
            operands = operands
                .into_iter()
                .map(|(operand, at)| self.normalize(operand, target, at).map(|v| (v, at)))
                .collect::<Result<_, _>>()?;
        }
        if operators.iter().any(Operator::is_comparison) {
            self.comparison(&mut operands)?;
        } else {
            self.arithmetic(&mut operands)?;
        }
        let symbols = self.host.symbols();
        mlc_eval::check_arithmetic::<M>(
            self.config,
            |i| (operands[i].0.constant.clone(), operands[i].1),
            &operators,
            symbols,
        )?;
        let first = operands.first().ok_or(ElirError { span })?.0.ty;
        let ty = infer::binary_result::<T, _>(&operators, first, symbols);
        let mut sources = Vec::with_capacity(operands.len());
        let mut types = Vec::with_capacity(operands.len());
        let mut recipes = Vec::with_capacity(operands.len());
        for (mut operand, at) in operands {
            types.push((operand.ty, at));
            recipes.push(operand.constant.take());
            sources.push(operand.into_input(at)?.source);
        }
        let constant = recipes
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .map(|values| ConstantValue::Infix(values, operators.clone()));
        let source = self
            .host
            .lower(self.config, sources, types, operators, ty, span);
        let mut result = Value::value(source, ty);
        result.constant = constant;
        Ok(result)
    }

    fn comparison(&mut self, operands: &mut [(Value<M>, Span)]) -> Result<(), ElirError> {
        for (op, at) in operands {
            if let Some(ConstantValue::Immediate(ConstantData::Scalar(literal))) = &op.constant
                && let Some((n, target)) = numeric::comparison_literal::<T>(
                    M::literal(literal),
                    M::literal_type(literal),
                    self.host.symbols(),
                )
            {
                self.host.check_range(self.config, n, target, *at)?;
                *op =
                    Value::scalar_constant(M::scalar(target, M::literal(literal).to_owned()), *at);
            }
        }
        Ok(())
    }

    fn arithmetic(&mut self, operands: &mut [(Value<M>, Span)]) -> Result<(), ElirError> {
        let Some(target) = numeric::integer_target::<T>(
            operands.iter().map(|(v, _)| (v.ty, v.constant.is_some())),
            self.host.symbols(),
        ) else {
            return Ok(());
        };
        let target = self.host.qualify(target, false);
        for (op, at) in operands {
            let symbols = self.host.symbols();
            if T::is_empty(op.ty)
                || !matches!(
                    symbols.get_type(op.ty).unqualified(symbols),
                    CompileType::Base(base) if base.data_type() == DataType::Integer
                )
                || self.host.qualify(op.ty, false) == target
            {
                continue;
            }
            let Some(recipe) = op.constant.take() else {
                continue;
            };
            let Some(literal) = recipe.scalar(self.config, self.host.symbols()) else {
                if self.config.is_poisoned() {
                    return Err(ElirError { span: *at });
                }
                continue;
            };
            if let Ok(value) = M::literal(&literal).parse::<i128>() {
                self.host.check_range(self.config, value, target, *at)?;
                let literal = M::scalar(target, M::literal(&literal).to_owned());
                op.ty = self.host.qualify(target, true);
                let replacement = Value::<M>::scalar_constant(literal, *at);
                op.source = replacement.source;
                op.constant = replacement.constant;
            } else {
                op.constant = Some(ConstantValue::Immediate(ConstantData::Scalar(literal)));
            }
        }
        Ok(())
    }

    pub fn compound_rhs(&mut self, value: crate::Input<'_>, target: M::TypeIndex) -> ResultOf<M> {
        let span = value.1;
        let value = self.compound_inner(value, target)?;
        self.normalize(value, target, span)
    }
    fn compound_inner(
        &mut self,
        (expr, span): crate::Input<'_>,
        target: M::TypeIndex,
    ) -> ResultOf<M> {
        match expr.into_kind() {
            crate::Kind::Group(inner) => {
                let mut operand = self.compound_inner(*inner, target)?;
                if let Some(source) = &mut operand.source {
                    source.set_span(span);
                }
                Ok(operand)
            }
            crate::Kind::Binary {
                operands,
                operators,
            } if operators != [Operator::Index] => {
                self.resolve(operands, operators, span, Some(target))
            }
            expr => self
                .host
                .resolve(self.config, (crate::Node::from_kind(expr), span)),
        }
    }
    fn normalize(&mut self, value: Value<M>, target: M::TypeIndex, span: Span) -> ResultOf<M> {
        let symbols = self.host.symbols();
        if let Some(literal) = value
            .constant
            .clone()
            .and_then(|r| r.scalar(self.config, symbols))
        {
            return self.host.prepare(
                self.config,
                Value::scalar_constant(literal, span),
                target,
                span,
            );
        }
        if self.config.is_poisoned() {
            return Err(ElirError { span });
        }
        let actual = value.ty;
        if T::is_empty(actual)
            || symbols.get_type(actual).unqualified(symbols)
                != symbols.get_type(target).unqualified(symbols)
        {
            self.host
                .invalid(self.config, Invalid::Mismatch { actual, target }, span);
            return Err(ElirError { span });
        }
        Ok(value)
    }
}

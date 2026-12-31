//! Typed values under construction and their compile-time recipes.
use crate::projection::Projection;
use mlc_elir::{ConstantData, ElirError, ExprResult, OperandInput, OperandSource, VariableId};
use mlc_eval::ConstantValue;
use mlc_syntax::{operators::Operator, parser::out::Span};

pub enum Usage {
    Read,
    WriteBinding,
    WriteThrough,
}
pub trait OperandModel: mlc_eval::Host {
    type Context: ?Sized;
    fn usage(ctx: &Self::Context, id: &VariableId<Self>, usage: Usage);
    fn shared_reference(ty: Self::TypeIndex, symbols: &Self::Symbols<'_>) -> bool;
    fn immutable_str(ty: Self::TypeIndex, symbols: &Self::Symbols<'_>) -> bool;
}

#[derive(Clone)]
pub struct ResolvedOperand<M: OperandModel> {
    pub source: Option<OperandSource<M>>,
    pub ty: M::TypeIndex,
    pub writable: bool,
    pub initializer: bool,
    pub constant: Option<ConstantValue<M>>,
}

impl<M: OperandModel> ResolvedOperand<M> {
    pub fn value(source: OperandSource<M>, ty: M::TypeIndex) -> Self {
        Self {
            source: Some(source),
            ty,
            writable: false,
            initializer: false,
            constant: None,
        }
    }

    pub fn passed_to(
        &self,
        target: M::TypeIndex,
        symbols: &M::Symbols<'_>,
        context: Option<&M::Context>,
    ) {
        if M::shared_reference(target, symbols) {
            self.shared_read(context);
        }
    }
    pub fn shared_read(&self, context: Option<&M::Context>) {
        if let Some(OperandSource::Result {
            value: ExprResult::Variable { id, .. },
            ..
        }) = &self.source
            && let Some(ctx) = context
        {
            M::usage(ctx, id, Usage::Read);
        }
    }
    // Fields and array elements require their owner to be writable. A
    // dereference writes the pointee, not the binding holding the reference.
    pub fn require_mutable_binding(&self, context: Option<&M::Context>) {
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
                    if let Some(ctx) = context {
                        M::usage(
                            ctx,
                            id,
                            if indirect {
                                Usage::WriteThrough
                            } else {
                                Usage::WriteBinding
                            },
                        );
                    }
                    return;
                }
                _ => return,
            }
        }
    }

    pub fn is_writable(&self, symbols: &M::Symbols<'_>) -> bool {
        self.writable && !M::immutable_str(self.ty, symbols)
    }
    pub fn into_constant(
        self,
        config: &mut M::Config,
        symbols: &M::Symbols<'_>,
    ) -> Option<ConstantData<M::TypeIndex, M::ConstValue>> {
        self.constant?.materialize(config, symbols)
    }

    pub fn has_constant_recipe(&self) -> bool {
        self.constant.is_some()
    }

    pub fn take_constant(
        &mut self,
        config: &mut M::Config,
        symbols: &M::Symbols<'_>,
    ) -> Option<ConstantData<M::TypeIndex, M::ConstValue>> {
        self.constant.take()?.materialize(config, symbols)
    }

    pub fn is_binding_reference(&self) -> bool {
        matches!(
            &self.source,
            Some(OperandSource::Result {
                value: ExprResult::Variable { .. } | ExprResult::Global { .. },
                ..
            })
        )
    }

    pub fn into_input(self, span: Span) -> Result<OperandInput<M>, ElirError> {
        Ok(OperandInput {
            source: self.source.ok_or(ElirError { span })?,
            target: None,
            transfer: None,
        })
    }

    pub fn unary(
        mut self,
        op: Operator,
        input_span: Span,
        span: Span,
        ty: M::TypeIndex,
        writable: bool,
    ) -> Result<Self, ElirError> {
        let constant = match op {
            Operator::Negate => self
                .constant
                .take()
                .map(|value| ConstantValue::Negated(Box::new(value))),
            Operator::LogicalNot if self.has_constant_recipe() => Some(ConstantValue::Deferred),
            _ => None,
        };
        let input = Box::new(self.into_input(input_span)?.source);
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
        Ok(ResolvedOperand {
            source: Some(source),
            ty,
            writable,
            initializer: false,
            constant,
        })
    }

    pub fn index(
        mut self,
        base_span: Span,
        mut index: Self,
        index_span: Span,
        span: Span,
        projection: Projection<M::TypeIndex>,
        context: Option<&M::Context>,
    ) -> Result<Self, ElirError> {
        let constant = if projection.through_ref {
            self.shared_read(context);
            None
        } else {
            self.constant
                .take()
                .zip(index.constant.take())
                .map(|(base, index)| {
                    ConstantValue::Index(Box::new(base), Box::new(index), index_span)
                })
        };
        // An expanded macro can project this place more than once. Retain the
        // type needed to bind a dynamic subscript once at the call site.
        let index_ty = index.ty;
        let mut subscript = index.into_input(index_span)?;
        if !matches!(
            subscript.source,
            OperandSource::Result {
                value: ExprResult::Const { .. },
                ..
            }
        ) {
            subscript.target = Some(index_ty);
        }
        let source = OperandSource::Index {
            base: Box::new(self.into_input(base_span)?.source),
            index: Box::new(subscript),
            owner: projection.owner,
            element_type: projection.ty,
            through_ref: projection.through_ref,
            writable: projection.writable,
            span,
        };
        Ok(ResolvedOperand {
            source: Some(source),
            ty: projection.ty,
            writable: projection.writable,
            initializer: false,
            constant,
        })
    }

    pub fn member(
        mut self,
        base_span: Span,
        field: usize,
        span: Span,
        projection: Projection<M::TypeIndex>,
        context: Option<&M::Context>,
    ) -> Result<Self, ElirError> {
        let constant = if projection.through_ref {
            self.shared_read(context);
            None
        } else {
            self.constant
                .take()
                .map(|base| ConstantValue::Field(Box::new(base), field))
        };
        let source = OperandSource::Member {
            base: Box::new(self.into_input(base_span)?.source),
            owner: projection.owner,
            member_type: projection.ty,
            through_ref: projection.through_ref,
            writable: projection.writable,
            field,
            span,
        };
        Ok(ResolvedOperand {
            source: Some(source),
            ty: projection.ty,
            writable: projection.writable,
            initializer: false,
            constant,
        })
    }

    pub fn immediate(
        ty: M::TypeIndex,
        value: ConstantData<M::TypeIndex, M::ConstValue>,
        span: Span,
        initializer: bool,
    ) -> Self {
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
    pub fn scalar_constant(literal: M::ConstValue, span: Span) -> Self {
        Self::immediate(
            M::literal_type(&literal),
            ConstantData::Scalar(literal),
            span,
            false,
        )
    }
    pub fn string(ty: M::TypeIndex, value: String, span: Span) -> Self {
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
}

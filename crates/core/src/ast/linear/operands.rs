use super::{ExprInst, ExprResult, OperandSource, Span};

impl ExprResult {
    pub(super) fn mutable_global_span(&self) -> Option<Span> {
        match self {
            Self::Global { id, span } if !id.constant => Some(*span),
            _ => None,
        }
    }
}

impl ExprInst {
    pub(super) fn mutable_global_span(&self) -> Option<Span> {
        self.find_operand(ExprResult::mutable_global_span)
    }

    pub(super) fn find_operand<'a, T>(
        &'a self,
        mut visit: impl FnMut(&'a ExprResult) -> Option<T>,
    ) -> Option<T> {
        match self {
            ExprInst::Call { callee, args, .. } => {
                if let super::Callee::Indirect { pointer, .. } = callee
                    && let Some(hit) = visit(pointer)
                {
                    return Some(hit);
                }
                args.iter().find_map(visit)
            }
            ExprInst::Intrinsic { args, .. } | ExprInst::Initialize { values: args, .. } => {
                args.iter().find_map(visit)
            }
            ExprInst::Binary { left, right, .. } => visit(left).or_else(|| visit(right)),
            ExprInst::Read { source, .. }
            | ExprInst::Copy { source, .. }
            | ExprInst::Prepare { source, .. }
            | ExprInst::EnumPayload { source, .. }
            | ExprInst::Move { source, .. }
            | ExprInst::RefCopy { source, .. }
            | ExprInst::DerefAddress { source, .. }
            | ExprInst::IndexBase { source, .. }
            | ExprInst::IndexAddress { index: source, .. }
            | ExprInst::RefOf { place: source, .. }
            | ExprInst::MutRefOf { place: source, .. }
            | ExprInst::SubRef { place: source, .. }
            | ExprInst::MemberAddress { base: source, .. }
            | ExprInst::Unary { input: source, .. }
            | ExprInst::InitializeUnion {
                payload: source, ..
            }
            | ExprInst::ShortCircuit {
                condition: source, ..
            } => visit(source),
            ExprInst::FunctionAddress { .. } | ExprInst::Todo { .. } => None,
        }
    }
}

impl OperandSource {
    pub(super) fn has_control(&self) -> bool {
        let has = |v: &super::OperandInput| v.source.has_control();
        match self {
            Self::Control { .. } => true,
            Self::Repack { source, extra, .. } => has(source) || extra.as_deref().is_some_and(has),
            Self::BoundCall { base, values, .. }
            | Self::IndirectCall {
                pointer: base,
                values,
                ..
            } => base.has_control() || values.iter().any(has),
            Self::Composite { operands, .. } => operands.iter().any(Self::has_control),
            Self::Unary { input, .. }
            | Self::Member { base: input, .. }
            | Self::Deref { source: input, .. } => input.has_control(),
            Self::Prepared(input, _) | Self::Union { payload: input, .. } => has(input),
            Self::Call { values, .. }
            | Self::Aggregate { values, .. }
            | Self::Intrinsic { values, .. } => values.iter().any(has),
            Self::Index { base, index, .. } => base.has_control() || has(index),
            Self::Result { .. }
            | Self::FunctionAddress { .. }
            | Self::String { .. }
            | Self::WideInt { .. }
            | Self::Todo { .. } => false,
        }
    }
    pub(super) fn set_span(&mut self, span: Span) {
        match self {
            Self::Result {
                value,
                span: source,
            } => {
                match value {
                    ExprResult::Variable { span: use_site, .. }
                    | ExprResult::Global { span: use_site, .. }
                    | ExprResult::Const { span: use_site, .. }
                    | ExprResult::ConstantData { span: use_site, .. }
                    | ExprResult::WideInt { span: use_site, .. } => *use_site = span,
                    _ => {}
                }
                *source = span;
            }
            Self::Repack { span: source, .. }
            | Self::BoundCall { span: source, .. }
            | Self::FunctionAddress { span: source, .. }
            | Self::Composite { span: source, .. }
            | Self::Unary { span: source, .. }
            | Self::Prepared(_, source)
            | Self::WideInt { span: source, .. }
            | Self::Intrinsic { span: source, .. }
            | Self::Todo { span: source, .. }
            | Self::Index { span: source, .. }
            | Self::Member { span: source, .. }
            | Self::Deref { span: source, .. }
            | Self::Call { span: source, .. }
            | Self::IndirectCall { span: source, .. }
            | Self::Aggregate { span: source, .. }
            | Self::Control { span: source, .. }
            | Self::Union { span: source, .. }
            | Self::String { span: source, .. } => *source = span,
        }
    }
}

pub(in crate::ast) fn transfer(
    operand: &OperandSource,
    source: super::TypeIndex,
    target: Option<super::TypeIndex>,
    symbols: &dyn crate::ast::symbols::Resolution,
) -> Option<super::Transfer> {
    use super::Transfer;
    use crate::ast::types::CompileType;
    let target = target?;
    if source.is_empty() || matches!(operand, OperandSource::Todo { .. }) {
        return None;
    }
    if matches!(
        operand,
        OperandSource::Result {
            value: ExprResult::Variable { .. } | ExprResult::Global { .. },
            ..
        } | OperandSource::Control { .. }
            | OperandSource::Member { .. }
            | OperandSource::Index { .. }
            | OperandSource::Deref { .. }
    ) && target.has_res(symbols)
        && source.has_res(symbols)
    {
        return Some(Transfer::Move { ty: source });
    }
    match (
        symbols.get_type(target).unqualified(symbols),
        symbols.get_type(source).unqualified(symbols),
    ) {
        (CompileType::Ref(destination), CompileType::Ref(source))
            if !destination.ownership && source.ownership =>
        {
            Some(Transfer::RefCopy {
                ty: target,
                mutable: destination.mut_base,
            })
        }
        _ => None,
    }
}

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
        let global = ExprResult::mutable_global_span;
        match self {
            ExprInst::Intrinsic { args, .. }
            | ExprInst::Call { args, .. }
            | ExprInst::Initialize { values: args, .. } => args.iter().find_map(global),
            ExprInst::Binary { left, right, .. } => global(left).or_else(|| global(right)),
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
            | ExprInst::CheckNonZero {
                divisor: source, ..
            }
            | ExprInst::Unary { input: source, .. }
            | ExprInst::InitializeUnion {
                payload: source, ..
            }
            | ExprInst::ShortCircuit {
                condition: source, ..
            } => global(source),
            ExprInst::FunctionAddress { .. } | ExprInst::Todo { .. } => None,
        }
    }
}

impl OperandSource {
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
            Self::FunctionAddress { span: source, .. }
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
        } | OperandSource::Member { .. }
            | OperandSource::Index { .. }
            | OperandSource::Deref { .. }
    ) && target.has_res(symbols)
        && source.has_res(symbols)
    {
        return Some(Transfer::Move { ty: source });
    }
    match (
        symbols.get_type(target).unqualified(),
        symbols.get_type(source).unqualified(),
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

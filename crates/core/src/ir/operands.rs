use super::*;
impl<M: Model> ExprResult<M> {
    pub fn mutable_global_span(&self) -> Option<Span> {
        match self {
            Self::Global { id, span } if !id.constant => Some(*span),
            _ => None,
        }
    }
}

impl<M: Model> ExprInst<M> {
    /// A freshly constructed aggregate owns its storage even when represented
    /// as a place. A projected field or element only aliases an existing owner.
    pub fn aggregate_owner(&self) -> Option<M::TypeIndex> {
        match self {
            Self::Initialize {
                init: Init::Aggregate { owner, .. },
                ..
            }
            | Self::InitializeUnion { owner, .. } => Some(*owner),
            _ => None,
        }
    }

    pub fn mutable_global_span(&self) -> Option<Span> {
        self.find_operand(ExprResult::mutable_global_span)
    }

    pub fn find_operand<'a, T>(
        &'a self,
        mut visit: impl FnMut(&'a ExprResult<M>) -> Option<T>,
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

impl<M: Model> OperandSource<M> {
    pub fn has_control(&self) -> bool {
        let has = |v: &OperandInput<M>| v.source.has_control();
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
    pub fn set_span(&mut self, span: Span) {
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

impl<T: Eq, V: Eq + AsRef<str>> ConstantData<T, V> {
    pub fn matches_pattern(&self, value: &Self) -> bool {
        match (self, value) {
            (Self::Scalar(pattern), Self::Scalar(value)) => pattern.as_ref() == value.as_ref(),
            _ => self == value,
        }
    }
}

impl<M: Model> ExprInst<M> {
    pub fn visit_operands<'a>(&'a self, mut visit: impl FnMut(&'a ExprResult<M>)) {
        self.find_operand(|operand| {
            visit(operand);
            None::<()>
        });
    }
}

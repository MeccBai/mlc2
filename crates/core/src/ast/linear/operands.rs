use super::{ExprInst, ExprResult, Span};

impl ExprInst {
    pub fn mutable_global_span(&self) -> Option<Span> {
        let global = |value: &ExprResult| match value {
            ExprResult::Global { id, span } if !id.constant => Some(*span),
            _ => None,
        };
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
            | ExprInst::MemberAddress { base: source, .. }
            | ExprInst::Unary { input: source, .. }
            | ExprInst::InitializeUnion {
                payload: source, ..
            }
            | ExprInst::ShortCircuit {
                condition: source, ..
            }
            | ExprInst::Result { value: source, .. } => global(source),
            ExprInst::FunctionAddress { .. } | ExprInst::Todo { .. } => None,
        }
    }
}

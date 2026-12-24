//! Definition-time checking of bound GSIR programs. The checker visits symbolic
//! operands directly, using the host to resolve declarations and type names.
//! A missing type is specialization-dependent and must not be guessed here.
use crate::{
    Block, Body, Callee, EnvBinding, Expr, Operand, Operation, Pattern, Region, Target, Variable,
    flow::{Event, Place},
    scopes::Flow,
};
use mlc_syntax::{operators::Operator, parser::out::*};
use std::collections::HashSet;
mod decision;
pub use decision::{DeferredReason, ProofResult, sequence_proof};
mod aggregate;
pub use aggregate::Aggregates;
mod calls;
mod expression;
pub use calls::{Calls, Signature};
mod flow;
mod lower;
mod positions;
mod properties;
mod types;
pub use properties::{Properties, Property, Template};
pub use types::{Projection, Shape, TypeSystem};

type Ty<H> = Option<<H as TypeSystem>::Type>;

/// The host owns concrete symbol lookup, overload resolution and interning.
/// It never needs to know the checker's locals, branch edges or move history.
pub trait Host: TypeSystem + Aggregates {
    /// An empty argument slot denotes a sequence with unknown width.
    fn spread_marker(&self) -> Self::Type;
    fn constant_slot(&mut self, slot: usize);
    fn duplicate_variable(&mut self, name: &str, span: Span);
    fn check_bare_return(&mut self, expected: Self::Type, span: Span);
    fn consumes_value(&self, t: Self::Type) -> bool;
    fn variable_type(&mut self, raw: &Spanned<TempType>) -> Ty<Self>;
    fn enum_label(&mut self, path: &TempPath) -> Option<usize>;
    fn missing_enum_label(&self, t: Self::Type, labels: &[usize]) -> bool;
    fn variant_count(&self, t: Self::Type) -> Option<usize>;
    fn propagation_success(&mut self, t: Self::Type, returns: Ty<Self>, span: Span) -> Ty<Self>;
    fn literal(&mut self, kind: &TempLiteralKind, text: &str, expected: Ty<Self>) -> Ty<Self>;
    fn field_on(&mut self, owner: Self::Type, name: &str, receiver: bool, span: Span) -> Ty<Self>;
    fn consuming(&self, owner: Self::Type, name: &str) -> bool;
    fn method(&mut self, owner: Self::Type, name: &str, args: &[Ty<Self>], span: Span) -> Ty<Self>;
    fn infix(&mut self, values: Vec<(Ty<Self>, Span)>, operators: &[Operator]) -> Ty<Self>;
    fn operator(
        &mut self,
        owner: Self::Type,
        op: &Operator,
        args: &[Ty<Self>],
        span: Span,
    ) -> Ty<Self>;
    fn path(&mut self, path: &TempPath, span: Span) -> Ty<Self>;
    fn function_address(&mut self, path: &TempPath, span: Span) -> Ty<Self>;
    type CallPlan;
    fn plan_call(
        &mut self,
        callee: &Callee,
        owner: Ty<Self>,
        receiver: bool,
        count: usize,
        expected: Ty<Self>,
        span: Span,
    ) -> Option<Self::CallPlan>;
    fn argument_targets(&mut self, plan: &Self::CallPlan, span: Span) -> Vec<Ty<Self>>;
    /// Keep the original operands for rules that inspect constants as well as types.
    fn finish_call(
        &mut self,
        plan: Self::CallPlan,
        args: &[Operand],
        actual: &[Ty<Self>],
        span: Span,
    ) -> Ty<Self>;
}

pub struct Verifier<'a, H: Host> {
    host: &'a mut H,
    slot_names: &'a [String],
    flow: Flow<Ty<H>>,
    returns: Ty<H>,
    result: Ty<H>,
}

/// The signature is already available from declaration analysis. Only const
/// signatures retain raw parameter types for definition-time resolution.
pub struct Definition<'a, T> {
    pub receiver: Option<T>,
    pub params: &'a [(T, String)],
    pub deferred: Option<(Vec<TempParam>, Option<Spanned<TempType>>)>,
    pub returns: Option<T>,
    pub span: Span,
}

impl<T: Copy> Definition<'_, T> {
    pub fn check<H: Host<Type = T>>(
        self,
        host: &mut H,
        body: &Body,
        constants: impl IntoIterator<Item = (String, TempType)>,
    ) {
        let Self {
            receiver,
            params,
            deferred,
            returns,
            span,
        } = self;
        let mut v = Verifier {
            host,
            slot_names: body.slot_names(),
            flow: Default::default(),
            result: None,
            returns,
        };
        if let Some(t) = receiver {
            v.flow.declare("self", Some(t));
        }
        for (t, name) in params {
            v.flow.declare(name, (!v.host.empty(*t)).then_some(*t));
        }
        if let Some((raw, result)) = deferred {
            for p in raw {
                let t = p.ty.as_ref().and_then(|(ty, _)| v.host.resolve(ty));
                v.flow.declare(&p.name, t);
            }
            v.returns = result.as_ref().and_then(|(ty, _)| v.host.resolve(ty));
        }
        for (name, ty) in constants {
            let ty = v.host.resolve(&ty);
            v.flow.declare(&name, ty);
        }
        let mut seen = HashSet::new();
        for t in params.iter().map(|p| p.0).chain(returns) {
            v.host.check_projection(t, span, &mut seen);
        }
        let _ = body.interpret(&mut v);
        v.finish_flow();
    }
}

impl<H: Host> Verifier<'_, H> {
    fn is_receiver(&self, mut base: &Operand) -> bool {
        while let Expr::Group(v) = &base.0 {
            base = v
        }
        matches!(base.0,Expr::Read(slot) if self.slot_names[slot]=="self")
    }
    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.host.diagnostic(span, message.into());
    }
}

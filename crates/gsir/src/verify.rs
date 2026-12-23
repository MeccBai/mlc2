//! Definition-time checking of bound GSIR programs. The checker consumes syntax
//! operands exactly once, using the host to resolve declarations and type names.
//! A missing type is specialization-dependent and must not be guessed here.
use crate::{
    Body, Operand, Operation, Region, Target,
    flow::{Event, Place},
    scopes::Flow,
};
use mlc_syntax::{operators::Operator, parser::out::*};
use std::collections::HashSet;
mod calls;
mod expression;
pub use calls::{Calls, Signature};
mod flow;
mod lower;
mod properties;
mod types;
pub use properties::{Properties, Property, Template};
pub use types::{Projection, Shape, TypeSystem};

type Ty<H> = Option<<H as TypeSystem>::Type>;

/// The host owns concrete symbol lookup, overload resolution and interning.
/// It never needs to know the checker's locals, branch edges or move history.
pub trait Host: TypeSystem {
    fn duplicate_variable(&mut self, name: &str, span: Span);
    fn consumes_value(&self, t: Self::Type) -> bool;
    fn variable_type(&mut self, raw: &Spanned<TempType>) -> Ty<Self>;
    fn enum_label(&mut self, path: &TempPath) -> Option<usize>;
    fn missing_enum_label(&self, t: Self::Type, labels: &[usize]) -> bool;
    fn variant_count(&self, t: Self::Type) -> Option<usize>;
    fn propagation_success(&mut self, t: Self::Type, span: Span) -> Ty<Self>;
    fn literal(&mut self, kind: &TempLiteralKind) -> Ty<Self>;
    fn field(&mut self, owner: Self::Type, name: &str, span: Span) -> Ty<Self>;
    fn consuming(&self, owner: Self::Type, name: &str) -> bool;
    fn method(&mut self, owner: Self::Type, name: &str, args: &[Ty<Self>], span: Span) -> Ty<Self>;
    fn operator(
        &mut self,
        owner: Self::Type,
        op: &Operator,
        args: &[Ty<Self>],
        span: Span,
    ) -> Ty<Self>;
    fn path(&mut self, path: &TempPath, span: Span) -> Ty<Self>;
    fn function_address(&mut self, path: &TempPath, span: Span);
    fn named_call(
        &mut self,
        path: &TempPath,
        explicit: Option<&[Spanned<TempType>]>,
        partial: bool,
        args: &[Ty<Self>],
        span: Span,
    ) -> Ty<Self>;
    fn associated_call(
        &mut self,
        owner: &TempType,
        name: &str,
        args: &[Ty<Self>],
        span: Span,
    ) -> Ty<Self>;
    fn indirect_call(&mut self, ty: Ty<Self>, actual: &[Ty<Self>], span: Span) -> Ty<Self>;
}

pub struct Verifier<'a, H: Host> {
    host: &'a mut H,
    params: &'a [String],
    flow: Flow<Ty<H>>,
    returns: Ty<H>,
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
            params: body.parameters(),
            flow: Default::default(),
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
    fn error(&mut self, span: Span, message: impl Into<String>) {
        self.host.diagnostic(span, message.into());
    }
}

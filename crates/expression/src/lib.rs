//! Syntax-directed resolution independent of compiler scopes and symbol storage.
use mlc_elir::ElirError;
use mlc_syntax::{
    operators::Operator,
    parser::out::{Span, Spanned, TempLiteralKind, TempPath, TempType},
};
pub mod aggregate;
pub mod binary;
pub mod builtin;
pub mod call;
pub mod control;
pub mod interface;
pub mod operand;
pub mod overload;
pub mod projection;
pub mod route;
pub enum Invalid {
    String,
    UnexpandedMacro,
}
#[derive(Clone, Copy)]
pub enum Access<'a> {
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
mod input;
pub use input::{Bound, Callee, Control, Input, IntoInput, Kind, Node, Slot, syntax};
type ResultOf<V> = Result<V, ElirError>;

/// Host operations requiring concrete types, local bindings or diagnostics.
pub trait Host<T, V> {
    fn poisoned(&self) -> bool;
    fn expected(&mut self, expr: &Node<'_>, target: T) -> Option<T>;
    fn list(&self, ty: T) -> bool;
    fn group(&self, value: V, span: Span) -> V;
    fn control(&mut self, stmt: Control<'_>, span: Span, target: Option<T>) -> ResultOf<V>;
    fn propagate(&mut self, value: Input<'_>, span: Span) -> ResultOf<V>;
    fn unary(
        &mut self,
        op: Operator,
        input: V,
        input_span: Span,
        access: Access<'_>,
        span: Span,
    ) -> ResultOf<V>;
    fn index(
        &mut self,
        base: V,
        base_span: Span,
        index: V,
        index_span: Span,
        span: Span,
    ) -> ResultOf<V>;
    fn binary(
        &mut self,
        operands: Vec<Input<'_>>,
        operators: Vec<Operator>,
        span: Span,
    ) -> ResultOf<V>;
    fn member(
        &mut self,
        base: V,
        base_span: Span,
        access: Access<'_>,
        name: &str,
        name_span: Span,
        indirect: bool,
        span: Span,
    ) -> ResultOf<V>;
    fn init(
        &mut self,
        name: Option<Spanned<TempType>>,
        target: Option<T>,
        values: Vec<Input<'_>>,
        span: Span,
    ) -> ResultOf<V>;
    fn array(&mut self, values: Vec<Input<'_>>, target: Option<T>, span: Span) -> ResultOf<V>;
    fn call<'a>(
        &mut self,
        callee: Callee<'a>,
        args: Vec<Input<'a>>,
        target: Option<T>,
        span: Span,
    ) -> ResultOf<V>;
    fn string_literal(&mut self, value: String, span: Span) -> ResultOf<V>;
    fn literal(&mut self, kind: TempLiteralKind, text: String, span: Span) -> ResultOf<V>;
    fn local(&mut self, slot: &Slot<'_>, span: Span) -> ResultOf<V>;
    fn path(&mut self, path: TempPath, span: Span) -> ResultOf<V>;
    fn require(
        &mut self,
        value: V,
        requirement: TempPath,
        allow_reference: bool,
        span: Span,
    ) -> ResultOf<V>;
    fn contains(&mut self, left: TempPath, right: TempPath, span: Span) -> ResultOf<V>;
    fn macro_literal(
        &mut self,
        target: Spanned<TempType>,
        literal: Input<'_>,
        check_only: bool,
        span: Span,
    ) -> ResultOf<V>;
    fn auto_call(
        &mut self,
        value: Input<'_>,
        method: String,
        argument_owner: Option<usize>,
        span: Span,
    ) -> ResultOf<V>;
    fn invalid(&mut self, reason: Invalid, span: Span) -> ElirError;
}

/// Propagate expected types only through expressions that can use them.
/// Resolve the subscript before its base, matching MLC evaluation order.
pub fn resolve<T: Copy, V>(
    host: &mut dyn Host<T, V>,
    (expr, span): Input<'_>,
    access: Access<'_>,
    expected: Option<T>,
) -> ResultOf<V> {
    let target = expected.and_then(|ty| host.expected(&expr, ty));
    if target.is_none() && host.poisoned() {
        return Err(ElirError { span });
    }
    match expr.into_kind() {
        Kind::Group(inner) => {
            let v = resolve(host, *inner, access, target)?;
            Ok(host.group(v, span))
        }
        Kind::Control(stmt) => host.control(*stmt, span, target),
        Kind::Unary {
            op: Operator::ConditionalReturn,
            value,
        } => host.propagate(*value, span),
        Kind::Unary { op, value } => {
            let at = value.1;
            let inner = if op == Operator::MutOf {
                Access::Write
            } else {
                Access::Read
            };
            let input = resolve(host, *value, inner, None)?;
            host.unary(op, input, at, access, span)
        }
        Kind::Binary {
            mut operands,
            operators,
        } if operators == [Operator::Index] && operands.len() == 2 => {
            let index = operands.pop().unwrap();
            let at = index.1;
            let index = resolve(host, index, Access::Read, None)?;
            let base = operands.pop().unwrap();
            let start = base.1;
            let base = resolve(host, base, access.through_element(), None)?;
            host.index(base, start, index, at, span)
        }
        Kind::Binary {
            operands,
            operators,
        } => host.binary(operands, operators, span),
        Kind::Member {
            base,
            name,
            indirect,
            name_span,
            ..
        } => {
            let at = base.1;
            let next = access.through_field(&name);
            let base = resolve(
                host,
                *base,
                if indirect { Access::Read } else { next },
                None,
            )?;
            host.member(base, at, next, &name, name_span, indirect, span)
        }
        Kind::Init {
            target: name,
            values,
        } => host.init(name, target, values, span),
        Kind::Array(values) => {
            let list = target.filter(|t| host.list(*t));
            host.array(values, list, span)
        }
        Kind::Call { callee, args } => host.call(callee, args, target, span),
        Kind::Literal {
            kind: TempLiteralKind::String,
            text,
        } => {
            let value = mlc_syntax::string_literal::decode(&text)
                .ok_or_else(|| host.invalid(Invalid::String, span))?;
            host.string_literal(value, span)
        }
        Kind::Literal { kind, text } => host.literal(kind, text, span),
        Kind::Local(slot) => host.local(slot, span),
        Kind::Path(path) => host.path(path, span),
        Kind::MacroRequire {
            value,
            requirement,
            allow_reference,
        } => {
            let operand = resolve(host, *value, Access::Read, None)?;
            host.require(operand, requirement, allow_reference, span)
        }
        Kind::MacroContain { left, right } => host.contains(left, right, span),
        Kind::UnexpandedSpread | Kind::MacroCall { .. } | Kind::MacroMember { .. } => {
            Err(host.invalid(Invalid::UnexpandedMacro, span))
        }
        Kind::MacroLiteral {
            target,
            literal,
            check_only,
        } => host.macro_literal(*target, *literal, check_only, span),
        Kind::MacroAutoCall {
            value,
            method,
            argument_owner,
        } => host.auto_call(*value, method, argument_owner, span),
    }
}

pub use mlc_context::{constant_eval, infer};
use mlc_diagnostic as diagnostic;
pub use mlc_syntax::{lexer, parser};
pub mod ast;

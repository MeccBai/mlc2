//! A shared expression cursor. Moving a syntax node consumes its owned fields.
//! Opening a GSIR node borrows its children; no template subtree is rebuilt.
use crate::ast::statement::Binding;
use crate::ast::{
    Config, TypeIndex,
    statement::Statement,
    symbols::{Resolution, StatementScope},
};
use mlc_gsir::{Callee as BoundCallee, Expr, Instruction, Operand};
use mlc_syntax::{
    operators::Operator,
    parser::out::{
        Span, Spanned, TempCallee, TempExpr, TempLiteralKind, TempPath, TempStmt, TempType,
    },
};
use std::{cell::OnceCell, sync::Arc};

/// One entry per lexical slot, local to a single specialization. Only name-based
/// APIs (e.g. pack expansion) need a path for a bound read.
pub struct Slot<'a> {
    pub name: &'a str,
    pub binding: OnceCell<Arc<Binding>>,
    path: OnceCell<TempPath>,
}
impl<'a> Slot<'a> {
    pub fn new(name: &'a str) -> Self {
        Self {
            name,
            binding: OnceCell::new(),
            path: OnceCell::new(),
        }
    }
    fn path(&self) -> &TempPath {
        self.path.get_or_init(|| TempPath {
            segments: vec![self.name.to_owned()],
        })
    }
}

pub type Input<'a> = Spanned<Node<'a>>;
pub trait IntoInput<'a> {
    fn into_input(self) -> Input<'a>;
}
impl<'a> IntoInput<'a> for Input<'a> {
    fn into_input(self) -> Self {
        self
    }
}
impl<'a> IntoInput<'a> for Spanned<TempExpr> {
    fn into_input(self) -> Input<'a> {
        syntax(self)
    }
}
pub fn syntax<'a>((expr, span): Spanned<TempExpr>) -> Input<'a> {
    (Node::Syntax(expr), span)
}

pub type LowerBlock = fn(
    &Bound<'_>,
    &Instruction,
    Span,
    &mut Config,
    &mut dyn Resolution,
    &mut dyn StatementScope,
) -> Statement;
#[derive(Clone)]
pub struct Bound<'a> {
    pub slots: &'a [Slot<'a>],
    pub returns: Option<TypeIndex>,
    pub lower: LowerBlock,
    fields: Option<Arc<Field>>,
}
struct Field {
    slot: usize,
    name: String,
    parent: Option<Arc<Field>>,
}
impl<'a> Bound<'a> {
    pub fn new(slots: &'a [Slot<'a>], returns: Option<TypeIndex>, lower: LowerBlock) -> Self {
        Self {
            slots,
            returns,
            lower,
            fields: None,
        }
    }
    pub(crate) fn with_field(&self, slot: usize, name: String) -> Self {
        Self {
            fields: Some(Arc::new(Field {
                slot,
                name,
                parent: self.fields.clone(),
            })),
            ..self.clone()
        }
    }
    fn field(&self, key: &Operand) -> Option<&str> {
        let Expr::Member {
            base,
            name,
            indirect: false,
            ..
        } = &key.0
        else {
            return None;
        };
        let Expr::Read(slot) = base.0 else {
            return None;
        };
        if name != "name" {
            return None;
        }
        let mut cursor = self.fields.as_deref();
        while let Some(f) = cursor {
            if f.slot == slot {
                return Some(&f.name);
            }
            cursor = f.parent.as_deref();
        }
        None
    }
    pub fn input(&self, (expr, s): &'a Operand) -> Input<'a> {
        (Node::Bound(expr, self.clone()), *s)
    }
}
pub enum Control<'a> {
    Syntax(TempStmt),
    Bound(&'a Instruction, Bound<'a>),
}
pub enum Node<'a> {
    Syntax(TempExpr),
    Bound(&'a Expr, Bound<'a>),

    Ready(Box<Kind<'a>>),
}
pub enum Callee<'a> {
    Expr(Box<Input<'a>>),
    Associated {
        owner: Spanned<TempType>,
        name: String,
    },
    /// Generated macro helper. The trailing heterogeneous argument types are inferred.
    PartialPath {
        path: TempPath,
        args: Vec<Spanned<TempType>>,
    },
    GenericPath {
        path: TempPath,
        args: Vec<Spanned<TempType>>,
    },
}

pub enum Kind<'a> {
    Local(&'a Slot<'a>),
    UnexpandedSpread,
    Control(Box<Control<'a>>),
    MacroLiteral {
        target: Box<Spanned<TempType>>,
        literal: Box<Input<'a>>,
        check_only: bool,
    },
    MacroRequire {
        value: Box<Input<'a>>,
        requirement: TempPath,
        allow_reference: bool,
    },
    MacroAutoCall {
        value: Box<Input<'a>>,
        method: String,
        argument_owner: Option<usize>,
    },
    MacroContain {
        left: TempPath,
        right: TempPath,
    },
    MacroCall {
        generics: Vec<Spanned<TempType>>,
        path: TempPath,
        args: Vec<Input<'a>>,
    },
    Literal {
        kind: TempLiteralKind,
        text: String,
    },
    Path(TempPath),
    Group(Box<Input<'a>>),
    Unary {
        op: Operator,
        value: Box<Input<'a>>,
    },
    Binary {
        operands: Vec<Input<'a>>,
        operators: Vec<Operator>,
    },
    Call {
        callee: Callee<'a>,
        args: Vec<Input<'a>>,
    },
    Member {
        generics: Vec<Spanned<TempType>>,
        base: Box<Input<'a>>,
        indirect: bool,
        name: String,
        name_span: Span,
    },
    Init {
        target: Option<Spanned<TempType>>,
        values: Vec<Input<'a>>,
    },
    Array(Vec<Input<'a>>),
    MacroMember {
        base: Box<Input<'a>>,
        indirect: bool,
        binding: Box<Input<'a>>,
    },
}

impl<'a> Node<'a> {
    pub fn from_kind(k: Kind<'a>) -> Self {
        Self::Ready(Box::new(k))
    }
    pub fn path(&self) -> Option<&TempPath> {
        match self {
            Self::Bound(Expr::Read(i), b) => Some(b.slots[*i].path()),
            Self::Syntax(TempExpr::Path(p)) | Self::Bound(Expr::Path(p), _) => Some(p),
            Self::Ready(k) => {
                if let Kind::Path(p) = k.as_ref() {
                    Some(p)
                } else {
                    None
                }
            }
            _ => None,
        }
    }
    pub fn is_literal(&self) -> bool {
        match self {
            Self::Syntax(TempExpr::Literal { .. }) | Self::Bound(Expr::Literal { .. }, _) => true,
            Self::Ready(k) => matches!(k.as_ref(), Kind::Literal { .. }),
            _ => false,
        }
    }
    pub fn is_call(&self) -> bool {
        match self {
            Self::Syntax(TempExpr::Call { .. }) | Self::Bound(Expr::Call { .. }, _) => true,
            Self::Ready(k) => matches!(k.as_ref(), Kind::Call { .. }),
            _ => false,
        }
    }
    pub fn is_group(&self) -> bool {
        match self {
            Self::Syntax(TempExpr::Group(_)) | Self::Bound(Expr::Group(_), _) => true,
            Self::Ready(k) => matches!(k.as_ref(), Kind::Group(_)),
            _ => false,
        }
    }
    pub fn is_array(&self) -> bool {
        match self {
            Self::Syntax(TempExpr::Array(_)) | Self::Bound(Expr::Array(_), _) => true,
            Self::Ready(k) => matches!(k.as_ref(), Kind::Array(_)),
            _ => false,
        }
    }
    pub fn is_init(&self) -> bool {
        match self {
            Self::Syntax(TempExpr::Init { .. }) | Self::Bound(Expr::Init { .. }, _) => true,
            Self::Ready(k) => matches!(k.as_ref(), Kind::Init { .. }),
            _ => false,
        }
    }
    pub fn is_member(&self) -> bool {
        match self {
            Self::Bound(Expr::MacroMember { binding, .. }, b) => b.field(binding).is_some(),
            Self::Syntax(TempExpr::Member { .. }) | Self::Bound(Expr::Member { .. }, _) => true,
            Self::Ready(k) => matches!(k.as_ref(), Kind::Member { .. }),
            _ => false,
        }
    }
    pub fn is_named_call(&self, name: &str) -> bool {
        let path = match self {
            Self::Syntax(TempExpr::Call {
                callee: TempCallee::Expr(e),
                ..
            }) => {
                if let TempExpr::Path(p) = &e.0 {
                    Some(p)
                } else {
                    None
                }
            }
            Self::Bound(
                Expr::Call {
                    callee: BoundCallee::Named((p, _)),
                    ..
                },
                _,
            ) => Some(p),
            Self::Ready(k) => {
                if let Kind::Call {
                    callee: Callee::Expr(e),
                    ..
                } = k.as_ref()
                {
                    e.0.path()
                } else {
                    None
                }
            }
            _ => None,
        };
        path.is_some_and(|p| p.segments == [name])
    }
    /// Inspect the constructor without resolving or copying any argument.
    pub(crate) fn constructor(&self) -> Option<&[String]> {
        use Expr as G;
        use TempExpr as S;
        let segments = match self {
            Self::Syntax(expr) => {
                let mut e = expr;
                while let S::Group(inner) = e {
                    e = &inner.0
                }
                match e {
                    S::Init {
                        target: Some((TempType::Path(p), _)),
                        ..
                    } => p.segments.as_slice(),
                    S::Call {
                        callee: TempCallee::Expr(c),
                        ..
                    } => {
                        let S::Path(p) = &c.0 else { return None };
                        p.segments.split_last()?.1
                    }
                    _ => return None,
                }
            }
            Self::Bound(expr, _) => {
                let mut e = *expr;
                while let G::Group(inner) = e {
                    e = &inner.0
                }
                match e {
                    G::Init {
                        target: Some((TempType::Path(p), _)),
                        ..
                    } => p.segments.as_slice(),
                    G::Call {
                        callee: BoundCallee::Named((p, _)),
                        ..
                    } => p.segments.split_last()?.1,
                    _ => return None,
                }
            }
            Self::Ready(k) => match k.as_ref() {
                Kind::Group(inner) => return inner.0.constructor(),
                Kind::Init {
                    target: Some((TempType::Path(p), _)),
                    ..
                } => p.segments.as_slice(),
                Kind::Call {
                    callee: Callee::Expr(c),
                    ..
                } => c.0.path()?.segments.split_last()?.1,
                _ => return None,
            },
        };
        (!segments.is_empty()).then_some(segments)
    }
    pub fn into_kind(self) -> Kind<'a> {
        match self {
            Self::Ready(k) => *k,

            Self::Syntax(e) => {
                let child = syntax;
                let call = |c| match c {
                    TempCallee::Expr(v) => Callee::Expr(Box::new(child(*v))),
                    TempCallee::Associated { owner, name } => Callee::Associated { owner, name },
                    TempCallee::GenericPath { path, args } => Callee::GenericPath { path, args },
                    TempCallee::PartialPath { path, args } => Callee::PartialPath { path, args },
                };
                match e {
                    TempExpr::Control(i) => Kind::Control(Box::new(Control::Syntax(*i))),
                    TempExpr::MacroLiteral {
                        target,
                        literal,
                        check_only,
                    } => Kind::MacroLiteral {
                        target,
                        literal: Box::new(child(*literal)),
                        check_only,
                    },
                    TempExpr::MacroRequire {
                        value,
                        requirement,
                        allow_reference,
                    } => Kind::MacroRequire {
                        value: Box::new(child(*value)),
                        requirement,
                        allow_reference,
                    },
                    TempExpr::MacroAutoCall {
                        value,
                        method,
                        argument_owner,
                    } => Kind::MacroAutoCall {
                        value: Box::new(child(*value)),
                        method,
                        argument_owner,
                    },
                    TempExpr::MacroContain { left, right } => Kind::MacroContain { left, right },
                    TempExpr::MacroCall {
                        generics,
                        path,
                        args,
                    } => Kind::MacroCall {
                        generics,
                        path,
                        args: args.into_iter().map(child).collect(),
                    },
                    TempExpr::Literal { kind, text } => Kind::Literal { kind, text },
                    TempExpr::Unary { op, value } => Kind::Unary {
                        op,
                        value: Box::new(child(*value)),
                    },
                    TempExpr::Binary {
                        operands,
                        operators,
                    } => Kind::Binary {
                        operands: operands.into_iter().map(child).collect(),
                        operators,
                    },
                    TempExpr::Call { callee, args } => Kind::Call {
                        callee: call(callee),
                        args: args.into_iter().map(child).collect(),
                    },
                    TempExpr::Member {
                        generics,
                        base,
                        indirect,
                        name,
                        name_span,
                    } => Kind::Member {
                        generics,
                        base: Box::new(child(*base)),
                        indirect,
                        name,
                        name_span,
                    },
                    TempExpr::Init { target, values } => Kind::Init {
                        target,
                        values: values.into_iter().map(child).collect(),
                    },
                    TempExpr::MacroMember {
                        base,
                        indirect,
                        binding,
                    } => Kind::MacroMember {
                        base: Box::new(child(*base)),
                        indirect,
                        binding: Box::new(child(*binding)),
                    },
                    TempExpr::Group(v) => Kind::Group(Box::new(child(*v))),
                    TempExpr::Array(v) => Kind::Array(v.into_iter().map(child).collect()),
                    TempExpr::Path(p) => Kind::Path(p),
                }
            }
            Self::Bound(e, b) => {
                let child = |v| b.input(v);
                let call = |c: &'a BoundCallee| match c {
                    BoundCallee::Named((p, s)) => {
                        Callee::Expr(Box::new((Node::from_kind(Kind::Path(p.clone())), *s)))
                    }
                    BoundCallee::Expr(v) => Callee::Expr(Box::new(child(v))),
                    BoundCallee::Associated { owner, name } => Callee::Associated {
                        owner: owner.clone(),
                        name: name.clone(),
                    },
                    BoundCallee::GenericPath { path, args } => Callee::GenericPath {
                        path: path.clone(),
                        args: args.clone(),
                    },
                    BoundCallee::PartialPath { path, args } => Callee::PartialPath {
                        path: path.clone(),
                        args: args.clone(),
                    },
                };
                match e {
                    Expr::Read(i) => Kind::Local(&b.slots[*i]),
                    Expr::Control(i) => Kind::Control(Box::new(Control::Bound(i, b))),
                    Expr::Spread { .. } => Kind::UnexpandedSpread,
                    Expr::MacroMember {
                        base,
                        indirect,
                        binding,
                    } if b.field(binding).is_some() => Kind::Member {
                        base: Box::new(child(base)),
                        indirect: *indirect,
                        generics: vec![],
                        name: b.field(binding).unwrap().into(),
                        name_span: binding.1,
                    },
                    Expr::MacroLiteral {
                        target,
                        literal,
                        check_only,
                    } => Kind::MacroLiteral {
                        target: target.clone(),
                        literal: Box::new(child(literal)),
                        check_only: *check_only,
                    },
                    Expr::MacroRequire {
                        value,
                        requirement,
                        allow_reference,
                    } => Kind::MacroRequire {
                        value: Box::new(child(value)),
                        requirement: requirement.clone(),
                        allow_reference: *allow_reference,
                    },
                    Expr::MacroAutoCall {
                        value,
                        method,
                        argument_owner,
                    } => Kind::MacroAutoCall {
                        value: Box::new(child(value)),
                        method: method.clone(),
                        argument_owner: *argument_owner,
                    },
                    Expr::MacroContain { left, right } => Kind::MacroContain {
                        left: left.clone(),
                        right: right.clone(),
                    },
                    Expr::MacroCall {
                        generics,
                        path,
                        args,
                    } => Kind::MacroCall {
                        generics: generics.clone(),
                        path: path.clone(),
                        args: args.iter().map(child).collect(),
                    },
                    Expr::Literal { kind, text } => Kind::Literal {
                        kind: *kind,
                        text: text.clone(),
                    },
                    Expr::Unary { op, value } => Kind::Unary {
                        op: op.clone(),
                        value: Box::new(child(value)),
                    },
                    Expr::Binary {
                        operands,
                        operators,
                    } => Kind::Binary {
                        operands: operands.iter().map(child).collect(),
                        operators: operators.clone(),
                    },
                    Expr::Call { callee, args } => Kind::Call {
                        callee: call(callee),
                        args: args.iter().map(child).collect(),
                    },
                    Expr::Member {
                        generics,
                        base,
                        indirect,
                        name,
                        name_span,
                    } => Kind::Member {
                        generics: generics.clone(),
                        base: Box::new(child(base)),
                        indirect: *indirect,
                        name: name.clone(),
                        name_span: *name_span,
                    },
                    Expr::Init { target, values } => Kind::Init {
                        target: target.clone(),
                        values: values.iter().map(child).collect(),
                    },
                    Expr::MacroMember {
                        base,
                        indirect,
                        binding,
                    } => Kind::MacroMember {
                        base: Box::new(child(base)),
                        indirect: *indirect,
                        binding: Box::new(child(binding)),
                    },
                    Expr::Group(v) => Kind::Group(Box::new(child(v))),
                    Expr::Array(v) => Kind::Array(v.iter().map(child).collect()),
                    Expr::Path(p) => Kind::Path(p.clone()),
                }
            }
        }
    }
}

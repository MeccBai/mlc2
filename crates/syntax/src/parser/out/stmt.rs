use super::{Span, Spanned, TempExpr, TempVar};

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TempCheck {
    pub span: Span,
    pub binding: Option<TempVar>,
    pub value: Spanned<TempExpr>,
    pub handler: Option<TempScope>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum TempMatchPattern {
    Default,
    Expression(Spanned<TempExpr>),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct MacroOrigin {
    pub definition: String,
    pub caller: String,
    pub span: Span,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TempScope {
    #[serde(default)]
    pub origin: Option<Box<MacroOrigin>>,
    pub statements: Vec<Spanned<TempStmt>>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TempEnvBinding {
    pub name: String,
    pub name_span: Span,
    pub value: Spanned<TempExpr>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TempVariantBinding {
    Match,
    Var,
    Val,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TempForBinding {
    Value,
    Ref,
    MutRef,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum TempStmt {
    Yield(Spanned<TempExpr>),
    Tail(Spanned<TempExpr>),
    StaticIf {
        condition: Spanned<TempExpr>,
        then_scope: TempScope,
        else_scope: Option<TempScope>,
    },
    StaticMatch {
        value: Spanned<TempExpr>,
        branches: Vec<(TempMatchPattern, TempScope)>,
    },
    MacroSelect {
        allow_reference: bool,
        value: Spanned<TempExpr>,
        cases: Vec<(super::TempPath, TempScope)>,
        fallback: TempScope,
    },
    MacroContain {
        left: super::TempPath,
        right: super::TempPath,
        then_scope: TempScope,
        else_scope: TempScope,
    },
    MacroPanic(String),
    Precheck {
        check: Box<TempCheck>,
        diagnostic: Option<Spanned<TempExpr>>,
        caller: Option<String>,
        function: bool,
    },
    MacroAssert(Spanned<TempExpr>),
    MacroFor {
        binding: Spanned<String>,
        sequence: Spanned<TempExpr>,
        scope: TempScope,
    },
    VariantMatch {
        kind: TempVariantBinding,
        binding: Spanned<String>,
        value: Spanned<TempExpr>,
        branches: Vec<(Option<Spanned<super::TempType>>, TempScope)>,
    },
    Variable(TempVar),
    CompoundAssignment {
        target: Spanned<TempExpr>,
        op: crate::operators::Operator,
        value: Spanned<TempExpr>,
    },
    Assignment {
        target: Spanned<TempExpr>,
        value: Spanned<TempExpr>,
    },
    Expression(Spanned<TempExpr>),
    Return(Option<Spanned<TempExpr>>),
    If {
        condition: Spanned<TempExpr>,
        then_scope: TempScope,
        else_scope: Option<TempScope>,
    },
    While {
        condition: Spanned<TempExpr>,
        scope: TempScope,
    },
    Match {
        value: Spanned<TempExpr>,
        branches: Vec<(TempMatchPattern, TempScope)>,
    },
    For {
        binding: Spanned<String>,
        mode: TempForBinding,
        iterator: Spanned<TempExpr>,
        scope: TempScope,
    },
    Anonymous(TempScope),
    Environment {
        bindings: Vec<TempEnvBinding>,
        scope: TempScope,
    },
    Continue,
    Break,
}

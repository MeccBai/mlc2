use super::{Span, Spanned, TempPath, TempType};
use crate::operators::Operator;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TempLiteralKind {
    Integer,
    Float,
    String,
    Boolean,
    Null,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum TempCallee {
    Expr(Box<Spanned<TempExpr>>),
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

impl TempCallee {
    pub fn dump(&self) -> String {
        match self {
            Self::Expr(expr) => expr.0.dump(),
            Self::Associated { owner, name } => format!("{}::{name}", owner.0.dump()),
            Self::PartialPath { path, args } | Self::GenericPath { path, args } => format!(
                "{}<{}>",
                path.segments.join("::"),
                args.iter()
                    .map(|(ty, _)| ty.dump())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum TempExpr {
    Control(Box<super::TempStmt>),
    MacroLiteral {
        target: Box<Spanned<TempType>>,
        literal: Box<Spanned<TempExpr>>,
        check_only: bool,
    },
    MacroRequire {
        value: Box<Spanned<TempExpr>>,
        requirement: TempPath,
        allow_reference: bool,
    },
    MacroAutoCall {
        value: Box<Spanned<TempExpr>>,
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
        args: Vec<Spanned<TempExpr>>,
    },
    Literal {
        kind: TempLiteralKind,
        text: String,
    },
    Path(TempPath),
    Group(Box<Spanned<TempExpr>>),
    Unary {
        op: Operator,
        value: Box<Spanned<TempExpr>>,
    },
    Binary {
        operands: Vec<Spanned<TempExpr>>,
        operators: Vec<Operator>,
    },
    Call {
        callee: TempCallee,
        args: Vec<Spanned<TempExpr>>,
    },
    Member {
        #[serde(default)]
        generics: Vec<Spanned<TempType>>,
        base: Box<Spanned<TempExpr>>,
        indirect: bool,
        name: String,
        name_span: Span,
    },
    Init {
        target: Option<Spanned<TempType>>,
        values: Vec<Spanned<TempExpr>>,
    },
    Array(Vec<Spanned<TempExpr>>),
    MacroMember {
        base: Box<Spanned<TempExpr>>,
        indirect: bool,
        binding: Box<Spanned<TempExpr>>,
    },
}

impl TempExpr {
    pub fn dump(&self) -> String {
        match self {
            Self::Control(stmt) => format!("{stmt:?}"),
            Self::MacroLiteral {
                target,
                literal,
                check_only,
            } => format!(
                "std::meta::{}<{}>({})",
                if *check_only { "value_check" } else { "insert" },
                target.0.dump(),
                literal.0.dump()
            ),
            Self::MacroRequire {
                value,
                requirement,
                allow_reference,
            } => format!(
                "std::meta::{}({}, {})",
                if *allow_reference {
                    "require_ref_check"
                } else {
                    "require_check"
                },
                value.0.dump(),
                requirement.segments.join("::")
            ),
            Self::MacroAutoCall { value, method, .. } => {
                format!("std::meta::auto_call({}, {method})", value.0.dump())
            }
            Self::MacroContain { left, right } => format!(
                "std::meta::contain({}, {})",
                left.segments.join("::"),
                right.segments.join("::")
            ),
            Self::MacroCall { path, generics, .. } => {
                let name = path.segments.join("::");
                if generics.is_empty() {
                    format!("{name}!(...)")
                } else {
                    let types = generics
                        .iter()
                        .map(|(ty, _)| ty.dump())
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("{name}!<{types}>(...)")
                }
            }
            Self::Literal { text, .. } => text.clone(),
            Self::Path(path) => path.segments.join("::"),
            Self::Group(inner) => format!("({})", inner.0.dump()),
            Self::Unary {
                op: crate::operators::Operator::ConditionalReturn,
                value,
            } => format!("{}?", value.0.dump()),
            Self::Unary { op, value } => format!("{op:?}({})", value.0.dump()),
            Self::Binary {
                operands,
                operators,
            } => {
                if operators == &[Operator::Index] && operands.len() == 2 {
                    return format!("{}[{}]", operands[0].0.dump(), operands[1].0.dump());
                }
                let mut parts = operands.iter().map(|(expr, _)| expr.dump());
                let first = parts.next().unwrap_or_default();
                let rest = operators
                    .iter()
                    .zip(parts)
                    .map(|(op, expr)| format!(" {op:?} {expr}"))
                    .collect::<String>();
                format!("({first}{rest})")
            }
            Self::Call { callee, args } => format!(
                "{}({})",
                callee.dump(),
                args.iter()
                    .map(|(arg, _)| arg.dump())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Member {
                base,
                indirect,
                name,
                generics,
                ..
            } => {
                let access = if *indirect { "->" } else { "." };
                let mut text = format!("{}{access}{name}", base.0.dump());
                if !generics.is_empty() {
                    let args = generics
                        .iter()
                        .map(|(arg, _)| arg.dump())
                        .collect::<Vec<_>>();
                    text.push_str(&format!("<{}>", args.join(", ")));
                }
                text
            }
            Self::MacroMember {
                base,
                indirect,
                binding,
            } => {
                let access = if *indirect { "->" } else { "." };
                format!(
                    "{}{access}std::meta::replace({})",
                    base.0.dump(),
                    binding.0.dump()
                )
            }
            Self::Init { target, values } => format!(
                "{}{{{}}}",
                target
                    .as_ref()
                    .map(|target| target.0.dump())
                    .unwrap_or_default(),
                values
                    .iter()
                    .map(|(value, _)| value.dump())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Array(values) => format!(
                "[{}]",
                values
                    .iter()
                    .map(|(value, _)| value.dump())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn call_dump_includes_explicit_type_arguments() {
        let span = (0..1).into();
        let call = TempExpr::Call {
            callee: TempCallee::GenericPath {
                path: TempPath {
                    segments: vec!["identity".into()],
                },
                args: vec![(
                    TempType::Path(TempPath {
                        segments: vec!["i32".into()],
                    }),
                    span,
                )],
            },
            args: vec![(
                TempExpr::Literal {
                    kind: TempLiteralKind::Integer,
                    text: "1".into(),
                },
                span,
            )],
        };
        assert_eq!(call.dump(), "identity<i32>(1)");
    }
}

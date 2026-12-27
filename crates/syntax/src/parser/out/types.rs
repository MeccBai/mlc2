use super::Spanned;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TempPath {
    pub segments: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TempArrayLength {
    Path(TempPath),
    Member(TempPath, String),
    Call(TempPath, TempPath),
}

impl TempArrayLength {
    pub fn dump(&self) -> String {
        match self {
            Self::Path(path) => path.segments.join("::"),
            Self::Member(path, member) => format!("{}.{member}", path.segments.join("::")),
            Self::Call(path, argument) => format!(
                "{}({})",
                path.segments.join("::"),
                argument.segments.join("::")
            ),
        }
    }
}

impl TempPath {
    pub fn join(self) -> String {
        self.segments.join("::")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum TempType {
    ConstArgument(Box<super::TempExpr>),
    Function {
        #[serde(default)]
        writes: Vec<(usize, usize)>,
        params: Vec<Spanned<TempType>>,
        returns: Option<Box<Spanned<TempType>>>,
        variadic: bool,
    },
    InferredResource,
    MutableStr,
    ConstStr,
    Resource {
        inner: Box<Spanned<TempType>>,
    },
    Array {
        element: Box<Spanned<TempType>>,
        length: usize,
    },
    MetaArray {
        element: Box<Spanned<TempType>>,
        length: Spanned<TempArrayLength>,
    },
    Path(TempPath),
    Generic {
        base: TempPath,
        args: Vec<Spanned<TempType>>,
    },
    Reference {
        inner: Box<Spanned<TempType>>,
        mutable: bool,
    },
    Projection(Box<Spanned<TempType>>, String),
    Associated(u32, Box<Spanned<TempType>>),
}

impl TempType {
    pub fn slot_prefix(slot: u32) -> String {
        if slot == 0 {
            "'".into()
        } else {
            format!("'{slot} ")
        }
    }

    // Each reference layer is a position. Aggregates bind as a whole and
    // function pointers own their nested signature's slot namespace.
    pub fn slot_marks(&self) -> Vec<(usize, u32)> {
        let mut marks = Vec::new();
        let mut ty = self;
        let mut depth = 0;
        loop {
            match ty {
                Self::Associated(slot, inner) => {
                    marks.push((depth, *slot));
                    ty = &inner.0;
                }
                Self::Reference { inner, .. } | Self::Resource { inner } => {
                    depth += 1;
                    ty = &inner.0;
                }
                _ => return marks,
            }
        }
    }
    pub fn dump(&self) -> String {
        match self {
            Self::ConstArgument(expr) => expr.dump(),
            Self::MutableStr => "mut str".into(),
            Self::ConstStr => "const str".into(),
            Self::Function {
                writes,
                params,
                returns,
                variadic,
            } => {
                let mut params = params
                    .iter()
                    .enumerate()
                    .map(|(i, ty)| {
                        format!("{}{}", ty.0.dump(), super::func::suffix(writes, i, false))
                    })
                    .collect::<Vec<_>>();
                if *variadic {
                    params.push("...".into());
                }
                let returns = returns
                    .as_ref()
                    .map(|ty| format!(" -> {}", ty.0.dump()))
                    .unwrap_or_default();
                format!("func({}){returns}", params.join(", "))
            }
            Self::InferredResource => "res".into(),
            Self::Resource { inner } => match &inner.0 {
                Self::Generic { base, args } => {
                    format!("res<{}, {}>", base.segments.join("::"), args[0].0.dump())
                }
                ty => format!("res<{}>", ty.dump()),
            },
            Self::Array { element, length } => format!("[{}:{length}]", element.0.dump()),
            Self::MetaArray { element, length } => {
                format!("[{}:{}]", element.0.dump(), length.0.dump())
            }
            Self::Path(path) => path.segments.join("::"),
            Self::Projection(owner, name) => format!("{}::{name}", owner.0.dump()),
            Self::Generic { base, args } => format!(
                "{}<{}>",
                base.segments.join("::"),
                args.iter()
                    .map(|(arg, _)| arg.dump())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::Associated(slot, inner) => {
                format!("{}{}", Self::slot_prefix(*slot), inner.0.dump())
            }
            Self::Reference { inner, mutable } => {
                if *mutable {
                    format!("$mut {}", inner.0.dump())
                } else {
                    format!("${}", inner.0.dump())
                }
            }
        }
    }
}

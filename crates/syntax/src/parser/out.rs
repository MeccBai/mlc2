pub mod expr;
pub mod func;
mod macro_func;
pub mod rewrite;
pub use macro_func::{TempMacroBinding, TempMacroFunc, TempMacroReceiver, TempMacroUnit};
pub mod stmt;
pub mod types;

use crate::ImportModule;

pub use crate::lexer::Span;

pub use expr::{TempCallee, TempExpr, TempLiteralKind};
pub use func::{
    ParamBinding, ReceiverKind, TempFunc, TempFuncSymbol, TempInterface, TempInterfaceSymbol,
    TempParam,
};
pub use stmt::{
    MacroOrigin, TempCheck, TempEnvBinding, TempForBinding, TempMatchPattern, TempScope, TempStmt,
    TempVariantBinding,
};
pub use types::{TempArrayLength, TempPath, TempType};

pub type Spanned<T> = (T, Span);
pub type TempModule = Vec<Spanned<TempGlobalStmt>>;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum TempVisibility {
    #[default]
    Private,
    Public,
    Export,
    Api,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TempGenericParam {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receiver_slot: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub specialization: Option<TempPath>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub const_type: Option<Spanned<TempType>>,
    /// Original caller of a macro Args operand, including through re-exports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument_owner: Option<usize>,
    pub name: String,
    pub name_span: Span,
    pub constraint: Option<Spanned<TempPath>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub constraint_args: Vec<Spanned<TempType>>,
}

impl TempGenericParam {
    pub fn dump(&self) -> String {
        if let Some((ty, _)) = &self.const_type {
            return format!("const {}: {}", self.name, ty.dump());
        }
        match &self.constraint {
            Some((path, _)) => {
                let name = format!(
                    "{}{}",
                    self.receiver_slot
                        .map(TempType::slot_prefix)
                        .unwrap_or_default(),
                    path.segments.join("::")
                );
                if self.constraint_args.is_empty() {
                    format!("{}: {name}", self.name)
                } else {
                    let args = self
                        .constraint_args
                        .iter()
                        .map(|(ty, _)| ty.dump())
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("{}: {name}<{args}>", self.name)
                }
            }
            None => self.name.clone(),
        }
    }

    pub fn dump_with_span(&self) -> String {
        let mut output = format!("{} @ {:?}", self.name, self.name_span);
        if let Some((path, span)) = &self.constraint {
            let slot = self
                .receiver_slot
                .map(TempType::slot_prefix)
                .unwrap_or_default();
            output.push_str(&format!(": {slot}{} @ {span:?}", path.segments.join("::")));
        }
        output
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TempUnitMember {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<String>,
    pub name: String,
    pub name_span: Span,
    pub ty: Spanned<TempType>,
    pub public: bool,
}

impl TempUnitMember {
    pub fn dump(&self) -> String {
        format!(
            "Member: {}\n    Public: {}\n    Type: {}",
            self.name,
            self.public,
            self.ty.0.dump()
        )
    }

    pub fn dump_with_span(&self) -> String {
        format!(
            "{}\n    Name position: {:?}\n    Type position: {:?}",
            self.dump(),
            self.name_span,
            self.ty.1
        )
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TempUnit {
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub primary: bool,
    pub resource: Option<TempResource>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub macro_units: Vec<Spanned<TempPath>>,
    #[serde(default)]
    pub is_union: bool,
    #[serde(default)]
    pub propagate: bool,
    pub visibility: TempVisibility,
    pub name: String,
    pub name_span: Span,
    pub generics: Vec<TempGenericParam>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<TempUnitMember>,
    pub members: Vec<TempUnitMember>,
    pub attributes: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum FfiPolicy {
    #[default]
    Deny,
    Allow,
    Only,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TempResource {
    #[serde(default)]
    pub ffi: FfiPolicy,
    #[serde(default)]
    pub no_send: bool,
    pub null: Spanned<Option<i128>>,
    pub release: Spanned<TempPath>,
    pub arguments: Vec<Spanned<TempType>>,
}

impl TempUnit {
    pub fn has_generic(&self) -> bool {
        !self.generics.is_empty()
    }

    pub fn dump(&self) -> String {
        self.dump_impl(false)
    }

    pub fn dump_with_span(&self) -> String {
        self.dump_impl(true)
    }

    fn dump_impl(&self, with_span: bool) -> String {
        let mut output = format!(
            "{}: {}\n    Visibility: {:?}\n    Attributes: {:?}\n    Generics: [{}]",
            if self.primary {
                "Unit template"
            } else if self.resource.is_some() {
                "Resource"
            } else if self.propagate {
                "Propagation union"
            } else if self.is_union {
                "Union"
            } else {
                "Unit"
            },
            self.name,
            self.visibility,
            self.attributes,
            self.generics
                .iter()
                .map(|generic| if with_span {
                    generic.dump_with_span()
                } else {
                    generic.dump()
                })
                .collect::<Vec<_>>()
                .join(", ")
        );
        for member in &self.members {
            let details = if with_span {
                member.dump_with_span()
            } else {
                member.dump()
            };
            output.push_str(&format!("\n    {}", details.replace('\n', "\n    ")));
        }
        output
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TempUsing {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub macro_target: bool,
    pub visibility: TempVisibility,
    pub name: String,
    pub name_span: Span,
    pub target: Spanned<TempType>,
}

impl TempUsing {
    pub fn dump(&self) -> String {
        format!(
            "Using: {}\n    Visibility: {:?}\n    Target: {}",
            self.name,
            self.visibility,
            self.target.0.dump()
        )
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum TempConstraints {
    Using(String),
    Assert(Box<(Spanned<TempType>, Spanned<TempType>)>),
    Type {
        path: TempPath,
        argument: Option<String>,
    },
    Interface(TempInterfaceSymbol),
    Alias(String, Spanned<TempType>),
}

impl TempConstraints {
    pub fn dump(&self) -> String {
        match self {
            Self::Using(name) => format!("using {name};"),
            Self::Alias(name, target) => format!("using {name} = {};", target.0.dump()),
            Self::Assert(pair) => {
                format!("generic_assert({}, {});", pair.0.0.dump(), pair.1.0.dump())
            }
            Self::Type { path, argument } => format!(
                "Type Requirement: {}\n    Argument: {:?}",
                path.segments.join("::"),
                argument
            ),
            Self::Interface(symbol) => format!("Interface Requirement: {}", symbol.dump()),
        }
    }
}

/// Positive capability expressions keep disjunctions intact for later verification.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum CapabilityExpr {
    And(Box<Spanned<Self>>, Box<Spanned<Self>>),
    Or(Box<Spanned<Self>>, Box<Spanned<Self>>),
    Equal(Spanned<TempType>, Spanned<TempType>),
    Call(TempPath, Vec<Spanned<TempType>>),
    All {
        source: Spanned<TempType>,
        members: bool,
        predicate: Spanned<TempType>,
    },
    Interface {
        target: Spanned<TempType>,
        parameters: Vec<TempGenericParam>,
        requirements: Vec<Spanned<TempConstraints>>,
    },
    MacroUnit {
        target: Spanned<TempType>,
        unit: Spanned<TempPath>,
    },
}

impl CapabilityExpr {
    pub fn dump(&self) -> String {
        match self {
            Self::And(left, right) | Self::Or(left, right) => {
                let op = if matches!(self, Self::And(..)) {
                    "&&"
                } else {
                    "||"
                };
                format!("({} {op} {})", left.0.dump(), right.0.dump())
            }
            Self::MacroUnit { target, unit } => format!("{}:{}", target.0.dump(), unit.0.segments.join("::")),
            Self::Equal(left, right) => format!("{} == {}", left.0.dump(), right.0.dump()),
            Self::Call(path, args) => format!(
                "{}({})",
                path.segments.join("::"),
                args.iter()
                    .map(|arg| arg.0.dump())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Self::All {
                source,
                members,
                predicate,
            } => {
                let mut input = source.0.dump();
                if *members {
                    input = format!("std::meta::members_of<{input}>()");
                }
                format!("all({input}, {})", predicate.0.dump())
            }
            Self::Interface {
                target,
                parameters,
                requirements,
            } => {
                let params = if parameters.is_empty() {
                    String::new()
                } else {
                    format!(
                        "<{}>",
                        parameters
                            .iter()
                            .map(TempGenericParam::dump)
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                let items = requirements
                    .iter()
                    .map(|r| r.0.dump())
                    .collect::<Vec<_>>()
                    .join("\n");
                format!("interface{params} {} {{ {items} }}", target.0.dump())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TempGeneric {
    pub visibility: TempVisibility,
    pub name: String,
    pub name_span: Span,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<TempGenericParam>,
    pub requirements: Vec<Spanned<TempConstraints>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression: Option<Spanned<CapabilityExpr>>,
    pub attributes: Vec<String>,
}

impl TempGeneric {
    /// Enumerate declared interface scopes in source order, including alternatives.
    /// This is a syntax query, not a list of guaranteed methods.
    pub fn visit_interfaces<'a>(
        &'a self,
        mut visit: impl FnMut(Span, &'a [TempGenericParam], &'a [Spanned<TempConstraints>]),
    ) {
        fn walk<'a>(
            (node, span): &'a Spanned<CapabilityExpr>,
            visit: &mut impl FnMut(Span, &'a [TempGenericParam], &'a [Spanned<TempConstraints>]),
        ) {
            match node {
                CapabilityExpr::And(a, b) | CapabilityExpr::Or(a, b) => {
                    walk(a, visit);
                    walk(b, visit);
                }
                CapabilityExpr::Interface {
                    parameters,
                    requirements,
                    ..
                } => visit(*span, parameters, requirements),
                _ => {}
            }
        }
        if let Some(expression) = &self.expression {
            walk(expression, &mut visit);
        } else {
            visit(self.name_span, &[], &self.requirements);
        }
    }

    pub fn dump(&self) -> String {
        self.dump_impl(false)
    }

    pub fn dump_with_span(&self) -> String {
        self.dump_impl(true)
    }

    fn dump_impl(&self, with_span: bool) -> String {
        let mut output = format!(
            "Generic: {}{}\n    Visibility: {:?}\n    Attributes: {:?}",
            self.name,
            if self.expression.is_some() {
                format!(
                    "({})",
                    self.parameters
                        .iter()
                        .map(TempGenericParam::dump)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            } else if self.parameters.is_empty() {
                String::new()
            } else {
                format!(
                    "<{}>",
                    self.parameters
                        .iter()
                        .map(TempGenericParam::dump)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            },
            self.visibility,
            self.attributes
        );
        if let Some((expression, span)) = &self.expression {
            output.push_str("\n    ");
            output.push_str(&expression.dump().replace('\n', "\n    "));
            if with_span {
                output.push_str(&format!("\n        Position: {span:?}"));
            }
        }
        for (requirement, span) in &self.requirements {
            output.push_str("\n    ");
            output.push_str(&requirement.dump().replace('\n', "\n    "));
            if with_span {
                output.push_str(&format!("\n        Position: {span:?}"));
            }
        }
        output
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TempEnum {
    #[serde(default)]
    pub propagate: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variant_attributes: Vec<Vec<String>>,
    pub visibility: TempVisibility,
    pub name: String,
    pub name_span: Span,
    pub variants: Vec<Spanned<String>>,
    #[serde(default)]
    pub underlying: Option<Spanned<TempType>>,
    #[serde(default)]
    pub values: Vec<Option<Spanned<TempExpr>>>,
    pub attributes: Vec<String>,
}

impl TempEnum {
    pub fn dump(&self) -> String {
        format!(
            "{}: {}\n    Visibility: {:?}\n    Variants: {:?}\n    Attributes: {:?}",
            if self.propagate {
                "Propagation enum"
            } else {
                "Enum"
            },
            self.name,
            self.visibility,
            self.variants
                .iter()
                .map(|(name, _)| name)
                .collect::<Vec<_>>(),
            self.attributes
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TempVar {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<String>,
    #[serde(default)]
    pub exported: bool,
    pub name: String,
    pub name_span: Span,
    pub ty: Option<Spanned<TempType>>,
    pub initializer: Spanned<TempExpr>,
    pub value_type: crate::language::ValueType,
}

impl TempVar {
    pub fn dump(&self) -> String {
        format!(
            "Global Variable: {}\n    Value Type: {:?}\n    Type: {}\n    Initializer: {}",
            self.name,
            self.value_type,
            self.ty
                .as_ref()
                .map(|(ty, _)| ty.dump())
                .unwrap_or_else(|| "None".into()),
            self.initializer.0.dump()
        )
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum TempInjectArg {
    CodeOf(TempPath),
    Value(TempExpr),
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TempInject {
    pub target: String,
    pub entry: String,
    pub args: Vec<Spanned<TempInjectArg>>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", content = "data")]
pub enum TempGlobalStmt {
    Driver(TempFunc),
    DriverAttribute(String),
    Inject(TempInject),
    MacroFunc(TempMacroFunc),
    MacroBinding(TempMacroBinding),
    MacroUnit(TempMacroUnit),
    Unit(TempUnit),
    Func(TempFunc),
    Interface(TempInterface),
    Using(TempUsing),
    Generic(TempGeneric),
    Enum(TempEnum),
    Import(ImportModule),
    Variable(TempVar),
}

impl TempGlobalStmt {
    pub fn dump(&self) -> String {
        match self {
            Self::Driver(f) => format!("Driver: {}", f.symbol.name),
            Self::DriverAttribute(name) => format!("Driver attribute: {name}"),
            Self::Inject(inject) => format!("Inject: {}::{}", inject.target, inject.entry),
            Self::MacroFunc(function) => format!("Macro function: {}!", function.name),
            Self::MacroBinding(binding) => format!("Macro binding: {}", binding.symbol.name),
            Self::MacroUnit(unit) => format!("Macro unit: {}", unit.name),
            Self::Unit(unit) => unit.dump(),
            Self::Func(function) => function.dump(),
            Self::Interface(interface) => interface.dump(),
            Self::Using(using) => using.dump(),
            Self::Generic(generic) => generic.dump(),
            Self::Enum(enum_) => enum_.dump(),
            Self::Import(import) => format!(
                "Import: {}\n    Exported: {}",
                import.path().join("::"),
                import.exported()
            ),
            Self::Variable(variable) => variable.dump(),
        }
    }

    pub fn dump_with_span(&self, span: Span) -> String {
        let details = match self {
            Self::Unit(unit) => unit.dump_with_span(),
            Self::Generic(generic) => generic.dump_with_span(),
            _ => self.dump(),
        };
        format!("{details}\n    Position: {span:?}")
    }
}

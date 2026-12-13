//! Compiler-owned callable identities; these are not external function symbols.

use crate::ast::{self, attribute, function, symbols, types};
use mlc_syntax::parser::out;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Builtin {
    CtfePrint,
    CtfePrintln,
    Todo,
    Abort,
    Panic,
    SourceLocation,
    HostOs,
    IsDebug,
    Alloc,
    NullAlloc,
    Address,
    Cast,
    Dealloc,
    ConstCStr,
    StrLen,
    StrFirstByte,
    StrAsPtr,
    StrFromParts,
    StrEq,
    StrAt,
    StrView,
    StrMutView,
    StrMutFromParts,
    Size,
    BitAnd,
    BitXor,
    BitOr,
    BitNot,
    BitShl,
    BitShr,
}

pub struct BuiltinDefinition {
    pub name: &'static str,
    pub kind: Builtin,
    pub type_arguments: usize,
    pub arguments: usize,
}

pub const FUNCTIONS: &[BuiltinDefinition] = &[
    BuiltinDefinition {
        name: "std::builtin::abort",
        kind: Builtin::Abort,
        type_arguments: 0,
        arguments: 0,
    },
    BuiltinDefinition {
        name: "std::builtin::__panic",
        kind: Builtin::Panic,
        type_arguments: 0,
        arguments: 2,
    },
    BuiltinDefinition {
        name: "std::builtin::source_location",
        kind: Builtin::SourceLocation,
        type_arguments: 0,
        arguments: 0,
    },
    BuiltinDefinition {
        name: "std::ctfe::__print",
        kind: Builtin::CtfePrint,
        type_arguments: 0,
        arguments: 1,
    },
    BuiltinDefinition {
        name: "std::ctfe::__println",
        kind: Builtin::CtfePrintln,
        type_arguments: 0,
        arguments: 1,
    },
    BuiltinDefinition {
        name: "std::builtin::is_debug",
        kind: Builtin::IsDebug,
        type_arguments: 0,
        arguments: 0,
    },
    BuiltinDefinition {
        name: "std::builtin::host_os",
        kind: Builtin::HostOs,
        type_arguments: 0,
        arguments: 0,
    },
    BuiltinDefinition {
        name: "std::mem::address",
        kind: Builtin::Address,
        type_arguments: 1,
        arguments: 1,
    },
    BuiltinDefinition {
        name: "std::bit::and",
        kind: Builtin::BitAnd,
        type_arguments: 0,
        arguments: 2,
    },
    BuiltinDefinition {
        name: "std::bit::xor",
        kind: Builtin::BitXor,
        type_arguments: 0,
        arguments: 2,
    },
    BuiltinDefinition {
        name: "std::bit::or",
        kind: Builtin::BitOr,
        type_arguments: 0,
        arguments: 2,
    },
    BuiltinDefinition {
        name: "std::bit::not",
        kind: Builtin::BitNot,
        type_arguments: 0,
        arguments: 1,
    },
    BuiltinDefinition {
        name: "std::bit::shl",
        kind: Builtin::BitShl,
        type_arguments: 0,
        arguments: 2,
    },
    BuiltinDefinition {
        name: "std::bit::shr",
        kind: Builtin::BitShr,
        type_arguments: 0,
        arguments: 2,
    },
    BuiltinDefinition {
        name: "size",
        kind: Builtin::Size,
        type_arguments: 1,
        arguments: 0,
    },
    BuiltinDefinition {
        name: "todo",
        kind: Builtin::Todo,
        type_arguments: 0,
        arguments: 0,
    },
    BuiltinDefinition {
        name: "str::len",
        kind: Builtin::StrLen,
        type_arguments: 0,
        arguments: 1,
    },
    BuiltinDefinition {
        name: "str::first_byte",
        kind: Builtin::StrFirstByte,
        type_arguments: 0,
        arguments: 1,
    },
    BuiltinDefinition {
        name: "str::as_ptr",
        kind: Builtin::StrAsPtr,
        type_arguments: 0,
        arguments: 1,
    },
    BuiltinDefinition {
        name: "str::from_parts",
        kind: Builtin::StrFromParts,
        type_arguments: 0,
        arguments: 2,
    },
    BuiltinDefinition {
        name: "str::eq",
        kind: Builtin::StrEq,
        type_arguments: 0,
        arguments: 2,
    },
    BuiltinDefinition {
        name: "str::at",
        kind: Builtin::StrAt,
        type_arguments: 0,
        arguments: 2,
    },
    BuiltinDefinition {
        name: "str::view",
        kind: Builtin::StrView,
        type_arguments: 0,
        arguments: 3,
    },
    BuiltinDefinition {
        name: "str::mut_view",
        kind: Builtin::StrMutView,
        type_arguments: 0,
        arguments: 3,
    },
    BuiltinDefinition {
        name: "str::mut_from_parts",
        kind: Builtin::StrMutFromParts,
        type_arguments: 0,
        arguments: 2,
    },
    BuiltinDefinition {
        name: "std::mem::alloc",
        kind: Builtin::Alloc,
        type_arguments: 1,
        arguments: 1,
    },
    BuiltinDefinition {
        name: "std::mem::null_alloc",
        kind: Builtin::NullAlloc,
        type_arguments: 1,
        arguments: 1,
    },
    BuiltinDefinition {
        name: "cast",
        kind: Builtin::Cast,
        type_arguments: 1,
        arguments: 1,
    },
    BuiltinDefinition {
        name: "std::mem::dealloc",
        kind: Builtin::Dealloc,
        type_arguments: 1,
        arguments: 1,
    },
    BuiltinDefinition {
        name: "const_c_str",
        kind: Builtin::ConstCStr,
        type_arguments: 0,
        arguments: 1,
    },
];

impl Builtin {
    pub fn bit_operator(self) -> Option<mlc_syntax::operators::Operator> {
        use mlc_syntax::operators::Operator;
        Some(match self {
            Self::BitAnd => Operator::BitAnd,
            Self::BitXor => Operator::BitXor,
            Self::BitOr => Operator::BitOr,
            Self::BitNot => Operator::BitNot,
            Self::BitShl => Operator::ShiftLeft,
            Self::BitShr => Operator::ShiftRight,
            _ => return None,
        })
    }
}

/// Identify a declaration provided by a compiler-owned module.
pub fn module_builtin(module: &str, name: &str) -> Option<Builtin> {
    lookup(&format!("{module}::{name}")).map(|definition| definition.kind)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinModule {
    Builtin,
    Ctfe,
    Meta,
    Bit,
    Mem,
}

pub const UNSAFE_MARKER: [&str; 3] = ["std", "meta", "Unsafe"];

impl BuiltinModule {
    pub fn for_import(path: &[String]) -> Option<Self> {
        let [namespace, module] = path else {
            return None;
        };
        match (namespace.as_str(), module.as_str()) {
            ("std", "builtin") => Some(Self::Builtin),
            ("std", "bit") => Some(Self::Bit),
            ("std", "mem") => Some(Self::Mem),
            ("std", "meta") => Some(Self::Meta),
            ("std", "ctfe") => Some(Self::Ctfe),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Builtin => "std::builtin",
            Self::Bit => "std::bit",
            Self::Mem => "std::mem",
            Self::Meta => "std::meta",
            Self::Ctfe => "std::ctfe",
        }
    }

    pub fn documentation(self, name: &str) -> Option<String> {
        if self != Self::Mem {
            return None;
        }
        let summary = match module_builtin(self.name(), name)? {
            Builtin::Alloc => "Allocate storage for count elements of T. Initialize each element before reading it.",
            Builtin::NullAlloc => "Allocate storage for count elements of T. Initialize each owner to its null sentinel and zero-fill ordinary fields.",
            Builtin::Address => "Create a mutable reference from a raw address. Ensure the address is valid, aligned and writable for T.",
            Builtin::Dealloc => "Release the allocation and consume its owner. All references into the allocation become invalid.",
            _ => unreachable!("missing documentation for std::mem builtin"),
        };
        Some(format!("{summary}\n\n**Safety:** All `std::mem` operations are low-level. They provide no direct memory safety checks. Use `#[unsafe]#` on the function or derive `std::meta::Unsafe` on its local Unit. The caller is responsible for valid access, bounds and lifetimes."))
    }

    pub fn declarations(self) -> crate::parser::TempModule {
        use crate::parser::out::{
            Span, TempFunc, TempFuncSymbol, TempGenericParam, TempGlobalStmt, TempParam, TempPath,
            TempType, TempVisibility,
        };
        let span: Span = (0..0).into();
        let ty = |name: &str| {
            (
                TempType::Path(TempPath {
                    segments: vec![name.into()],
                }),
                span,
            )
        };
        let reference = || {
            (
                TempType::Reference {
                    inner: Box::new(ty("T")),
                    mutable: true,
                },
                span,
            )
        };
        let resource = || {
            (
                TempType::Resource {
                    inner: Box::new(reference()),
                },
                span,
            )
        };
        let mut declarations = Vec::new();
        if self == Self::Builtin {
            declarations.push((
                TempGlobalStmt::Enum(out::TempEnum {
                    visibility: TempVisibility::Export,
                    name: "System".into(),
                    name_span: span,
                    variants: ["Windows", "Linux", "Macos"]
                        .into_iter()
                        .map(|name| (name.into(), span))
                        .collect(),
                    underlying: None,
                    values: vec![],
                    attributes: vec![],
                }),
                span,
            ));
        }
        declarations.extend(FUNCTIONS.iter().filter_map(|definition| {
            let (module, name) = definition.name.rsplit_once("::")?;
            if module != self.name() {
                return None;
            }
            let (parameters, return_type) = match definition.kind {
                Builtin::CtfePrint | Builtin::CtfePrintln => (vec![("text", ty("str"))], None),
                Builtin::Abort => (vec![], None),
                Builtin::Panic => (vec![("message", ty("str")), ("location", ty("str"))], None),
                Builtin::SourceLocation => (vec![], Some(ty("str"))),
                Builtin::HostOs => (vec![], Some(ty("System"))),
                Builtin::IsDebug => (vec![], Some(ty("bool"))),
                Builtin::Alloc | Builtin::NullAlloc => {
                    (vec![("count", ty("u64"))], Some(resource()))
                }
                Builtin::Dealloc => (vec![("pointer", resource())], None),
                Builtin::Address => (vec![("address", ty("u64"))], Some(reference())),
                // The call checker handles scalar types and width-dependent results.
                _ => (
                    vec![("value", ty("u64")), ("rhs", ty("u64"))],
                    Some(ty("u64")),
                ),
            };
            Some((
                TempGlobalStmt::Func(TempFunc {
                    symbol: TempFuncSymbol {
                        constant: !matches!(self, Self::Mem | Self::Ctfe),
                        visibility: TempVisibility::Export,
                        name: name.into(),
                        name_span: span,
                        generics: (0..definition.type_arguments)
                            .map(|_| TempGenericParam {
                                const_type: None,
                                name: "T".into(),
                                name_span: span,
                                constraint: None,
                                allow_reference: false,
                                constraint_args: vec![],
                            })
                            .collect(),
                        params: parameters
                            .into_iter()
                            .take(definition.arguments)
                            .map(|(name, ty)| TempParam {
                                environment: false,
                                name: name.into(),
                                name_span: span,
                                ty: Some(ty),
                            })
                            .collect(),
                        return_type,
                        attributes: vec![],
                    },
                    body: None,
                }),
                span,
            ))
        }));
        declarations
    }
}

pub fn lookup(name: &str) -> Option<&'static BuiltinDefinition> {
    FUNCTIONS.iter().find(|definition| definition.name == name)
}

impl function::FuncSymbol {
    pub fn builtin(&self) -> Option<Builtin> {
        self.attributes
            .iter()
            .find_map(|attribute| match attribute {
                attribute::FuncAttribute::Builtin(kind) => Some(*kind),
                _ => None,
            })
    }
}

/// Constant-only intrinsics lower directly to typed literals, never call symbols.
pub(crate) fn numeric_constant(
    path: &[String],
) -> Option<(types::base_type::DataType, usize, bool, String)> {
    use types::base_type::DataType;
    let (ty, operation) = match path {
        [ty, operation] => (ty, operation),
        [namespace, ty, operation] if namespace == "std" => (ty, operation),
        _ => return None,
    };
    if let Some(bits) = ty
        .strip_prefix('i')
        .or_else(|| ty.strip_prefix('u'))
        .and_then(|bits| bits.parse::<usize>().ok())
    {
        if ![8, 16, 32, 64].contains(&bits)
            || !matches!(
                ty.as_str(),
                "i8" | "i16" | "i32" | "i64" | "u8" | "u16" | "u32" | "u64"
            )
        {
            return None;
        }
        let signed = ty.starts_with('i');
        let value = match operation.as_str() {
            "max" => (1i128 << (bits - usize::from(signed))) - 1,
            "min" => {
                if signed {
                    -(1i128 << (bits - 1))
                } else {
                    0
                }
            }
            _ => return None,
        };
        return Some((DataType::Integer, bits, signed, value.to_string()));
    }
    let (bits, value) = match ty.as_str() {
        "f32" => (
            32,
            match operation.as_str() {
                "max" => f32::MAX as f64,
                "min" => f32::MIN as f64,
                "min_positive" => f32::MIN_POSITIVE as f64,
                "epsilon" => f32::EPSILON as f64,
                _ => return None,
            },
        ),
        "f64" => (
            64,
            match operation.as_str() {
                "max" => f64::MAX,
                "min" => f64::MIN,
                "min_positive" => f64::MIN_POSITIVE,
                "epsilon" => f64::EPSILON,
                _ => return None,
            },
        ),
        _ => return None,
    };
    Some((DataType::Float, bits, true, value.to_string()))
}

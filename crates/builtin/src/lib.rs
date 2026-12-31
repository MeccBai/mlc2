//! Compiler-owned modules and builtin declarations.

pub mod dispatch;
pub mod invoke;
mod numeric;
pub use mlc_core::builtin::{AtomicInstruction, AtomicOp, Builtin, Order};
use mlc_syntax::parser::out;
pub use numeric::numeric_constant;

pub struct BuiltinDefinition {
    pub requires_unsafe: bool,
    pub name: &'static str,
    pub kind: Builtin,
    pub type_arguments: usize,
    pub arguments: usize,
}

mod table;
pub use table::FUNCTIONS;

/// Identify a declaration provided by a compiler-owned module.
pub fn module_builtin(module: &str, name: &str) -> Option<Builtin> {
    lookup(&format!("{module}::{name}")).map(|definition| definition.kind)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinModule {
    Atomic,
    Env,
    Builtin,
    Ctfe,
    Meta,
    Bit,
    Mem,
}

pub const UNSAFE_MARKER: [&str; 3] = ["std", "meta", "Unsafe"];

impl BuiltinModule {
    const MODULES: &[(Self, &str)] = &[
        (Self::Builtin, "std::builtin"),
        (Self::Env, "std::env::intrinsics"),
        (Self::Atomic, "std::atomic::intrinsics"),
        (Self::Bit, "std::bit"),
        (Self::Mem, "std::mem"),
        (Self::Meta, "std::meta"),
        (Self::Ctfe, "std::ctfe"),
    ];

    pub fn for_import(path: &[String]) -> Option<Self> {
        Self::MODULES.iter().find_map(|&(module, name)| {
            name.split("::")
                .eq(path.iter().map(String::as_str))
                .then_some(module)
        })
    }

    pub fn name(self) -> &'static str {
        Self::MODULES
            .iter()
            .find_map(|&(module, name)| (module == self).then_some(name))
            .expect("builtin module name")
    }

    pub fn documentation(self, name: &str) -> Option<String> {
        if self == Self::Env {
            return Some(
                match name {
                    "argc" => "Count process arguments, including the executable at index zero.",
                    "arg" => "Borrow a process argument. The index must be less than argc().",
                    _ => return None,
                }
                .into(),
            );
        }
        if self == Self::Builtin {
            return Some(match name {
                "abort" => "Terminate the program immediately.",
                "source_location" => "Get the source location at the call site.\n\n**Returns:** The rendered source location as `file:line:column`.",
                "System" => "Operating-system identifier returned by `host_os`. Variants are `Windows`, `Linux` and `Macos`.",
                "host_os" => "Query the operating system hosting the compiler.\n\n**Returns:** The compiler host operating system.",
                "is_debug" => "Query whether the current build uses debug mode.\n\n**Returns:** True for non-release builds.",
                _ => return None,
            }.into());
        }
        if self != Self::Mem {
            return None;
        }
        let summary = match module_builtin(self.name(), name)? {
            Builtin::Alloc => {
                "Allocate storage for count elements of T. Initialize each element before reading it."
            }
            Builtin::UnsafeCreate => {
                "Move a value into a new allocation. Release it exactly once with unsafe_delete."
            }
            Builtin::UnsafeDelete => "Destroy and free one object returned by unsafe_create.",
            Builtin::GetAddr => {
                "Get a reference or function pointer address as a target-sized unsigned integer."
            }
            Builtin::NullAlloc => {
                "Allocate storage for count elements of T. Initialize each owner to its null sentinel and zero-fill ordinary fields."
            }
            Builtin::Address => {
                "Create a mutable reference from a raw address. Ensure the address is valid, aligned and writable for T."
            }
            Builtin::Dealloc => {
                "Release the allocation and consume its owner. All references into the allocation become invalid."
            }
            _ => unreachable!("missing documentation for std::mem builtin"),
        };
        Some(format!(
            "{summary}\n\n**Safety:** All `std::mem` operations are low-level. They provide no direct memory safety checks. Use `#[unsafe]#` on the function or derive `std::meta::Unsafe` on its local Unit. The caller is responsible for valid access, bounds and lifetimes."
        ))
    }

    pub fn declarations(self) -> mlc_syntax::parser::TempModule {
        use mlc_syntax::parser::out::{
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
        // Process entry supplies the definitions using the ordinary MML ABI.
        if self == Self::Env {
            return ["argc", "arg"]
                .into_iter()
                .map(|name| {
                    let indexed = name == "arg";
                    (
                        TempGlobalStmt::Func(TempFunc {
                            symbol: TempFuncSymbol {
                                writes: vec![],
                                primary: false,
                                constant: false,
                                visibility: TempVisibility::Export,
                                name: name.into(),
                                name_span: span,
                                generics: vec![],
                                attributes: vec![],
                                params: if indexed {
                                    vec![TempParam {
                                        attributes: vec![],
                                        environment: false,
                                        binding: out::ParamBinding::Val,
                                        name: "index".into(),
                                        name_span: span,
                                        ty: Some(ty("u64")),
                                    }]
                                } else {
                                    vec![]
                                },
                                return_type: Some(ty(if indexed { "str" } else { "u64" })),
                            },
                            body: None,
                        }),
                        span,
                    )
                })
                .collect();
        }
        let mut declarations = Vec::new();
        let enumeration: Option<(&str, &[&str])> = match self {
            Self::Atomic => Some((
                "Order",
                &["Relaxed", "Acquire", "Release", "AcqRel", "SeqCst"],
            )),
            Self::Builtin => Some(("System", &["Windows", "Linux", "Macos"])),
            _ => None,
        };
        if let Some((name, variants)) = enumeration {
            declarations.push((
                TempGlobalStmt::Enum(out::TempEnum {
                    propagate: false,
                    variant_attributes: vec![],
                    visibility: TempVisibility::Export,
                    name: name.into(),
                    name_span: span,
                    variants: variants.iter().map(|&name| (name.into(), span)).collect(),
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
                Builtin::Atomic(op) => {
                    let mut params = vec![("pointer", ty("u64"))];
                    if op != AtomicOp::Load {
                        params.push(("value", ty("u64")));
                    }
                    if op == AtomicOp::CompareExchange {
                        params.extend([
                            ("desired", ty("u64")),
                            ("success", ty("Order")),
                            ("failure", ty("Order")),
                        ]);
                    } else {
                        params.push(("order", ty("Order")));
                    }
                    (params, (op != AtomicOp::Store).then(|| ty("u64")))
                }
                Builtin::CtfePrint | Builtin::CtfePrintln | Builtin::CtfeError => {
                    (vec![("text", ty("str"))], None)
                }
                Builtin::Abort => (vec![], None),
                Builtin::Panic => (vec![("message", ty("str")), ("location", ty("str"))], None),
                Builtin::SourceLocation => (vec![], Some(ty("str"))),
                Builtin::HostOs => (vec![], Some(ty("System"))),
                Builtin::IsDebug => (vec![], Some(ty("bool"))),
                Builtin::Alloc | Builtin::NullAlloc => {
                    (vec![("count", ty("u64"))], Some(resource()))
                }
                Builtin::UnsafeCreate => (vec![("value", ty("T"))], Some(reference())),
                Builtin::UnsafeDelete => (vec![("pointer", reference())], None),
                Builtin::GetAddr => (vec![("pointer", ty("u64"))], Some(ty("u64"))),
                Builtin::Dealloc => (vec![("pointer", resource())], None),
                Builtin::Address => (vec![("address", ty("u64"))], Some(reference())),
                // The call checker handles scalar types and width-dependent results.
                _ => (
                    vec![
                        ("value", ty("u64")),
                        ("rhs", ty("u64")),
                        ("desired", ty("u64")),
                    ],
                    Some(ty("u64")),
                ),
            };
            Some((
                TempGlobalStmt::Func(TempFunc {
                    symbol: TempFuncSymbol {
                        writes: vec![],
                        primary: false,
                        constant: !matches!(self, Self::Mem | Self::Ctfe)
                            && !matches!(
                                definition.kind,
                                Builtin::Abort
                                    | Builtin::Panic
                                    | Builtin::VPtr
                                    | Builtin::VMutPtr
                                    | Builtin::ResVPtr
                                    | Builtin::ReturnOf
                                    | Builtin::ArgsOf
                                    | Builtin::Types
                                    | Builtin::Predicate(_)
                                    | Builtin::Tuple
                                    | Builtin::VTable
                                    | Builtin::ResVTable
                            ),
                        visibility: TempVisibility::Export,
                        name: name.into(),
                        name_span: span,
                        generics: (0..definition.type_arguments)
                            .map(|_| TempGenericParam {
                                receiver_slot: None,
                                specialization: None,
                                const_type: None,
                                name: "T".into(),
                                name_span: span,
                                constraint: None,
                                argument_owner: None,
                                constraint_args: vec![],
                            })
                            .collect(),
                        params: parameters
                            .into_iter()
                            .take(definition.arguments)
                            .map(|(name, ty)| TempParam {
                                attributes: Vec::new(),
                                environment: false,
                                binding: mlc_syntax::parser::out::ParamBinding::Val,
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

/// Only native spellings bypass module lookup. Imported functions, including
/// aliases, carry the builtin identity of their resolved declaration.
pub fn call_definition(
    path: &[String],
    shadowed: bool,
    resolved: Option<Builtin>,
) -> Option<&'static BuiltinDefinition> {
    if !shadowed
        && (path.len() == 1 || path.first().is_some_and(|p| p == "str"))
        && let Some(def) = lookup(&path.join("::"))
    {
        return Some(def);
    }
    let kind = resolved?;
    FUNCTIONS.iter().find(|d| d.kind == kind)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn unsafe_permission_is_attached_to_the_operation() {
        use Builtin::*;
        for function in FUNCTIONS {
            assert_eq!(
                function.requires_unsafe,
                matches!(
                    function.kind,
                    Address | UnsafeCreate | UnsafeDelete | GetAddr | Alloc | NullAlloc | Dealloc
                ),
                "{}",
                function.name
            );
        }
    }

    #[test]
    fn builtin_module_names_round_trip() {
        let mut names = HashSet::new();
        for &(module, name) in BuiltinModule::MODULES {
            assert!(names.insert(name));
            let path: Vec<_> = name.split("::").map(str::to_owned).collect();
            assert_eq!(BuiltinModule::for_import(&path), Some(module));
            assert_eq!(module.name(), name);
        }
        assert_eq!(
            BuiltinModule::for_import(&["std".into(), "atomic".into()]),
            None
        );
    }
}

pub fn is_type_predicate(name: &str) -> bool {
    matches!(
        name,
        "is_enum" | "is_unit" | "is_union" | "is_base" | "is_ref" | "is_func"
    )
}
pub fn is_meta_intrinsic(name: &str) -> bool {
    is_type_predicate(name)
        || matches!(
            name,
            "str"
                | "name"
                | "type_name"
                | "return_of"
                | "args_of"
                | "members_of"
                | "options_of"
                | "variants_of"
                | "insert"
                | "value_check"
                | "replace"
                | "assert"
                | "require_check"
                | "require_ref_check"
                | "auto_call"
                | "contain"
        )
}
pub fn is_macro_symbol(name: &str) -> bool {
    is_meta_intrinsic(name)
        || matches!(
            name,
            "Args"
                | "Pack"
                | "Unsafe"
                | "panic"
                | "Type"
                | "Arg"
                | "Name"
                | "Generic"
                | "Types"
                | "Values"
        )
}

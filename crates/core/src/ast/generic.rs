use crate::visibility::TempVisibilityExt;

use crate::ast::arena::{
    ArenaIndex, FuncArena, GenericArena, GenericIndex, InterfaceArena, NamedArena,
};

use crate::ast::{
    TypeIndex, config,
    config::Config,
    function, generic,
    symbol_name::SymbolName,
    symbols::Resolution,
    symbols::{EnumBool, SymbolTable},
    types::CompileType::{Base, Enum},
    types::{CompileType, UnitType, resolve_type_with_bindings},
};

use crate::diagnostic::error::{CompileError, ConstraintError, IllegalUseError, ResolveError};
use crate::parser::out::{Span, TempConstraints, TempGeneric, TempInterfaceSymbol, TempPath};
use std::collections::HashMap;
use std::sync::LazyLock;
mod diagnostics;
mod instantiate;
mod lower;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InterfaceRequire {
    pub contract: super::contract::Contract,
    pub name: String,
    pub ret_type: Option<TypeIndex>,
    pub params: Vec<(TypeIndex, String)>,
    pub receiver: crate::parser::out::ReceiverKind,
    pub owner: bool,
}

impl InterfaceRequire {
    pub fn new(
        config: &mut Config,
        prototype: TempInterfaceSymbol,
        symbols: &mut dyn Resolution,
        span: Span,
        bindings: &HashMap<String, TypeIndex>,
    ) -> Option<Self> {
        let name = SymbolName::callable(None, &prototype.name);

        let contract = super::contract::Contract::signature(
            &prototype.params,
            prototype.return_type.as_ref().map(|r| &r.0),
            prototype
                .receiver
                .present()
                .then_some(prototype.receiver_slot),
        );
        let temp_ret_temp = prototype.return_type;

        let ret_type = match temp_ret_temp {
            Some(temp_ret) => Some(resolve_type_with_bindings(
                config, temp_ret, symbols, bindings,
            )?),
            None => None,
        };

        let params = prototype
            .params
            .into_iter()
            .map(|param| {
                let temp_ty = match param.ty {
                    Some(ty) => ty,
                    None => {
                        config.submit_error(CompileError::Resolve(ResolveError::MissingType), span);
                        return None;
                    }
                };
                resolve_type_with_bindings(config, temp_ty, symbols, bindings)
                    .map(|ty| (ty, param.name))
            })
            .collect::<Option<Vec<_>>>()?;

        Some(Self {
            name,
            ret_type,
            params,
            contract,
            receiver: prototype.receiver,
            owner: prototype.owner.is_some(),
        })
    }

    pub fn check(&self, param: TypeIndex, symbols: &dyn Resolution) -> bool {
        self.failure(param, symbols).is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GenericTypeRequire {
    Operator(mlc_syntax::operators::Operator),
    Integer,
    Float,
    Signed,
    MinBits(usize),
    MaxBits(usize),
}

static TYPE_REQUIRE_MAP: LazyLock<HashMap<&'static str, GenericTypeRequire>> =
    LazyLock::new(|| {
        let mut m = HashMap::new();
        m.insert("is_int", GenericTypeRequire::Integer);
        m.insert("is_float", GenericTypeRequire::Float);
        m.insert("is_signed", GenericTypeRequire::Signed);
        m.insert("max_bits", GenericTypeRequire::MaxBits(0));
        m.insert("min_bits", GenericTypeRequire::MinBits(0));
        m
    });

fn supports_operator(
    ty: TypeIndex,
    op: &mlc_syntax::operators::Operator,
    symbols: &dyn Resolution,
) -> bool {
    use mlc_syntax::operators::Operator::*;
    if op.is_call() {
        if matches!(
            symbols.get_type(ty).unqualified(symbols),
            CompileType::Function(_)
        ) {
            return true;
        }
        let Some((index, generic)) = crate::ast::linear::build::call_target(ty, symbols) else {
            return false;
        };
        use crate::parser::out::ReceiverKind;
        return match symbols.get_interface(index, generic).receiver {
            ReceiverKind::Shared => true,
            ReceiverKind::Exclusive => matches!(op, CallMut | CallOnce),
            ReceiverKind::Value | ReceiverKind::MutableValue => matches!(op, CallOnce),
            ReceiverKind::None => false,
        };
    }
    if let Some((file, name)) = crate::ast::attribute::validate::unit_origin(ty, symbols) {
        return matches!(
            symbols
                .table(file)
                .operator_interfaces
                .get(&(name.to_owned(), op.clone()))
                .map(Vec::as_slice),
            Some([_])
        );
    }
    match symbols.get_type(ty).unqualified(symbols) {
        CompileType::List(_) => matches!(op, Index | IndexMut),
        CompileType::Ref(r) => {
            matches!(op, Index | Dereference) || (matches!(op, IndexMut | DerefMut) && r.mut_base)
        }
        Base(_) if ty.is_integer(symbols) || ty.is_float(symbols) => {
            !matches!(op, Index | IndexMut | Dereference | DerefMut)
        }
        Base(_) | Enum(_) => matches!(op, Equal | NotEqual),
        _ => false,
    }
}

impl GenericTypeRequire {
    fn builtin(path: &TempPath) -> Option<&str> {
        let [name] = path.segments.as_slice() else {
            return None;
        };
        name.strip_prefix("generic_")
    }

    pub fn convert(ident: &str) -> Option<Self> {
        TYPE_REQUIRE_MAP.get(ident).cloned()
    }

    pub fn new(
        config: &mut Config,
        prototype: (TempPath, Option<String>),
        span: Span,
    ) -> Option<Self> {
        let (name, arg) = prototype;
        let Some(ident) = Self::builtin(&name) else {
            config.submit_error(
                CompileError::Resolve(ResolveError::Constraint(
                    ConstraintError::InvalidRequirement,
                )),
                span,
            );
            return None;
        };

        if ident == "operator" {
            let tag = arg
                .as_deref()
                .ok_or(ConstraintError::NoArgument)
                .and_then(|name| {
                    crate::ast::attribute::operator_tag(name)
                        .ok_or(ConstraintError::InvalidArgument)
                });
            return match tag {
                Ok(op) => Some(Self::Operator(op)),
                Err(error) => {
                    config
                        .submit_error(CompileError::Resolve(ResolveError::Constraint(error)), span);
                    None
                }
            };
        }
        let Some(require) = Self::convert(ident) else {
            config.submit_error(
                CompileError::Resolve(ResolveError::Constraint(ConstraintError::NoRequirements)),
                span,
            );
            return None;
        };

        match require {
            Self::MaxBits(_) | Self::MinBits(_) => {
                let Some(arg) = arg else {
                    config.submit_error(
                        CompileError::Resolve(ResolveError::Constraint(
                            ConstraintError::NoArgument,
                        )),
                        span,
                    );
                    return None;
                };
                let Ok(bits) = arg.parse::<usize>() else {
                    config.submit_error(
                        CompileError::Resolve(ResolveError::Constraint(
                            ConstraintError::InvalidArgument,
                        )),
                        span,
                    );
                    return None;
                };
                Some(match require {
                    Self::MaxBits(_) => Self::MaxBits(bits),
                    Self::MinBits(_) => Self::MinBits(bits),
                    _ => unreachable!(),
                })
            }
            _ if arg.is_some() => {
                config.submit_error(
                    CompileError::Resolve(ResolveError::Constraint(
                        ConstraintError::InvalidArgument,
                    )),
                    span,
                );
                None
            }
            _ => Some(require),
        }
    }

    pub fn check(&self, param: TypeIndex, symbols: &dyn Resolution) -> bool {
        match self {
            Self::Operator(op) => supports_operator(param, op, symbols),
            GenericTypeRequire::Integer => param.is_integer(symbols),
            GenericTypeRequire::Float => param.is_float(symbols),
            GenericTypeRequire::Signed => param.is_signed(symbols),
            GenericTypeRequire::MinBits(bits) => {
                let size = param.size(symbols);
                let param_bits = size * 8;
                param_bits >= *bits
            }
            GenericTypeRequire::MaxBits(bits) => {
                let size = param.size(symbols);
                let param_bits = size * 8;
                param_bits <= *bits
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Constraints {
    Using(String, GenericIndex),
    Interface(InterfaceRequire),
    Type(GenericTypeRequire),
}

impl Constraints {
    pub fn check(&self, param: TypeIndex, symbols: &dyn Resolution) -> bool {
        match self {
            Constraints::Using(name, _) => {
                super::types::callable::associated_type(param, name, symbols, None).is_some()
            }
            Constraints::Interface(interface) => interface.check(param, symbols),
            Constraints::Type(requirement) => requirement.check(param, symbols),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenericRequire {
    pub(crate) projection: Option<super::types::callable::Projection>,
    pub(crate) type_pack: bool,
    pub(crate) allow_reference: bool,
    pub name: String,
    pub requires: Vec<Constraints>,
    pub(crate) parameters: Vec<GenericIndex>,
    pub(crate) application: Option<(GenericIndex, Vec<TypeIndex>)>,
    pub attributes: Vec<String>,
    pub exported: bool,
}

impl GenericRequire {
    pub fn empty(name: String) -> Self {
        Self {
            name,
            requires: Vec::new(),
            parameters: vec![],
            application: None,
            projection: None,
            type_pack: false,
            allow_reference: false,
            attributes: Vec::new(),
            exported: false,
        }
    }

    pub fn new(
        config: &mut Config,
        prototype: TempGeneric,
        symbols: &mut dyn Resolution,
    ) -> (Self, Span) {
        let name_span = prototype.name_span;
        let (names, indices, mut types) = function::bindings::generics(
            config,
            "require",
            &prototype.name,
            prototype.parameters,
            symbols,
        );
        let parameters = names.iter().map(|name| indices[name]).collect();
        let mut requires = Vec::new();
        for (temp, span) in &prototype.requirements {
            if let TempConstraints::Using(name) = temp {
                if types.contains_key(name) {
                    super::const_generic::invalid(
                        config,
                        &format!("Duplicate associated type `{name}`"),
                        *span,
                    );
                    continue;
                }
                let key = SymbolName::generic_param("associated", &prototype.name, name);
                let id = symbols
                    .local_mut()
                    .generics
                    .requires
                    .insert(key.clone(), GenericRequire::empty(key));
                let ty = symbols
                    .local_mut()
                    .types
                    .insert(SymbolName::generic_type(id), CompileType::Generic(id));
                types.insert(name.clone(), ty);
                requires.push(Constraints::Using(name.clone(), id));
            }
        }
        for (temp, span) in prototype.requirements {
            if config.is_poisoned() {
                break;
            }
            let additions = match temp {
                TempConstraints::Using(_) => continue,
                TempConstraints::Type { path, argument }
                    if GenericTypeRequire::builtin(&path).is_some() =>
                {
                    GenericTypeRequire::new(config, (path, argument), span)
                        .map(|rule| vec![Constraints::Type(rule)])
                }
                TempConstraints::Type { path, argument } => {
                    if argument.is_some() {
                        config.submit_error(
                            CompileError::Resolve(ResolveError::Constraint(
                                ConstraintError::InvalidArgument,
                            )),
                            span,
                        );
                        None
                    } else if let Some(index) = Self::find(config, &path, symbols) {
                        let require = symbols.get_generic(index);
                        if require.parameters.is_empty() {
                            Some(require.requires.clone())
                        } else {
                            config.submit_error(
                                CompileError::IllegalUse(IllegalUseError::GenericCountMismatch),
                                span,
                            );
                            None
                        }
                    } else {
                        config.submit_error(
                            CompileError::Resolve(ResolveError::UnknownConstraint),
                            span,
                        );
                        None
                    }
                }
                TempConstraints::Interface(function) => {
                    InterfaceRequire::new(config, function, symbols, span, &types)
                        .map(|rule| vec![Constraints::Interface(rule)])
                }
            };
            if let Some(additions) = additions {
                if let Err(reason) = Self::merge(&mut requires, additions, symbols) {
                    config.submit_error(
                        CompileError::Resolve(ResolveError::Constraint(
                            ConstraintError::ConflictingRequirements { reason },
                        )),
                        span,
                    );
                }
            }
        }
        (
            Self {
                name: prototype.name,
                requires,
                parameters,
                application: None,
                projection: None,
                type_pack: false,
                allow_reference: false,
                attributes: prototype.attributes,
                exported: prototype.visibility.normal_export(config, &name_span),
            },
            name_span,
        )
    }

    pub fn check(&self, param: TypeIndex, symbols: &dyn Resolution) -> bool {
        self.requires
            .iter()
            .all(|requirement| requirement.check(param, symbols))
    }
}

pub type UnitArena = NamedArena<UnitType>;
pub type UnitIndex = ArenaIndex<UnitType>;

#[derive(Debug, Clone, PartialEq)]
pub struct GenericTable {
    pub requires: GenericArena,
    pub units: UnitArena,
    pub functions: FuncArena,
    pub interfaces: InterfaceArena,
}

impl GenericTable {
    pub fn new() -> Self {
        Self::for_file(config::FileId::new(1))
    }

    pub fn for_file(file_id: config::FileId) -> Self {
        Self {
            requires: GenericArena::for_file(file_id),
            units: UnitArena::for_file(file_id),
            functions: FuncArena::for_file(file_id),
            interfaces: InterfaceArena::for_file(file_id),
        }
    }
}

impl GenericIndex {
    pub fn check(&self, param: TypeIndex, symbols: &dyn Resolution) -> bool {
        let generic = symbols.get_generic(*self);
        generic.check(param, symbols)
    }

    pub fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        span: Span,
    ) -> Option<TypeIndex> {
        if let Some(query) = symbols.get_generic(self).projection.clone() {
            return query.instantiate(config, params, symbols, span);
        }
        let param = match params.get(&self) {
            Some(param) => *param,
            None => {
                config.submit_error(CompileError::Resolve(ResolveError::UnknownGeneric), span);
                return None;
            }
        };

        let requirement = symbols.get_generic(self);
        let allow_reference = requirement.allow_reference;
        if requirement.type_pack {
            return matches!(symbols.get_type(param), CompileType::TypePack(_)).then_some(param);
        }
        (requirement.application.is_some()
            || self.check_bound_candidate(param, symbols, config, span, allow_reference))
        .then_some(param)
    }
}

impl TypeIndex {
    pub fn instantiation(
        self,
        config: &mut Config,
        params: &HashMap<GenericIndex, TypeIndex>,
        symbols: &mut dyn Resolution,
        actives: Option<&function::InstantiationActives>,
        span: Span,
    ) -> Option<TypeIndex> {
        mlc_syntax::stack::instantiation(config.current_file());
        if config.is_poisoned() {
            return None;
        }
        let value = self.is_immutable(symbols);
        let ty = symbols.get_type(self).unqualified(symbols).clone();
        match ty {
            CompileType::TypePack(_) => Some(self),
            CompileType::MacroType(_) => panic!("Macro metadata reached runtime generic matching"),
            CompileType::Str | Base(_) | Enum(_) => Some(self),
            CompileType::Function(function) if !function.is_generic(symbols) => Some(self),
            CompileType::Function(function) => function
                .instantiation(config, params, symbols, actives, span)
                .map(|index| index.with_immutability(value, symbols)),
            CompileType::Generic(generic) => generic
                .instantiation(config, params, symbols, span)
                .map(|index| index.with_immutability(value, symbols)),
            CompileType::Unit(unit) if !unit.has_generic() => Some(self),
            CompileType::Unit(unit) => unit
                .instantiation(config, params, symbols, actives, span)
                .map(|index| index.with_immutability(value, symbols)),
            CompileType::List(list) => list
                .instantiation(config, params, symbols, actives, span)
                .map(|index| index.with_immutability(value, symbols)),
            CompileType::Ref(ref_type) => ref_type
                .instantiation(config, params, symbols, actives, span)
                .map(|index| index.with_immutability(value, symbols)),
            CompileType::Qualified { .. } => unreachable!(),
        }
    }
}

#[cfg(test)]
mod tests;

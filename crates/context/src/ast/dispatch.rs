//! Declaration-site checking for explicit dispatch tables.
use super::{
    Config, ExportSymbol, GenericIndex, TypeIndex,
    arena::InterfaceIndex,
    builtins::Builtin,
    capability, constraints,
    symbol_name::SymbolName,
    symbols::Resolution,
    types::{
        CompileType, FunctionType, TypeContext, TypeLookup, UnitType,
        base_type::DataType,
        resolve_type_with_bindings,
        unit_type::{Deconstruct, UnitMember},
    },
};
use crate::ast::ops::*;
use crate::ast::symbols::SymbolLookup;
use crate::{
    diagnostic::error::{CompileError, IllegalUseError},
    parser::out::{Span, Spanned, TempPath, TempType, TempVar},
};
use std::collections::HashMap;

use crate::ast::types::FunctionBinding;
use mlc_builtin::dispatch as rules;
pub type Contract = rules::Contract<GenericIndex, TypeIndex>;
pub type Pointer = rules::Pointer<GenericIndex, TypeIndex>;
pub type Table = rules::Table<GenericIndex, TypeIndex, InterfaceIndex>;

fn reject<T>(config: &mut Config, span: Span, name: impl Into<String>) -> Option<T> {
    config.submit_error(
        CompileError::IllegalUse(IllegalUseError::InvalidDispatch {
            reason: name.into(),
        }),
        span,
    );
    None
}
pub fn builtin(config: &Config, path: &TempPath, s: &dyn SymbolLookup) -> Option<Builtin> {
    let path = path.segments.join("::");
    let path = s.using_target(config, &path).unwrap_or(path);
    let ExportSymbol::Function { index, generic } = s.named_export(config, &path)? else {
        return None;
    };
    s.get_function(index, generic).builtin()
}
fn contract(
    config: &mut Config,
    arg: Spanned<TempType>,
    s: &mut dyn Resolution,
    cx: &dyn TypeContext,
) -> Option<Contract> {
    let (base, args) = match arg.0 {
        TempType::Path(path) => (path, vec![]),
        TempType::Generic { base, args } => (base, args),
        _ => return reject(config, arg.1, "expected a generic constraint"),
    };
    let Some(template) = constraints::find(config, &base, s) else {
        return reject(config, arg.1, "unknown generic constraint");
    };
    let args = args
        .into_iter()
        .map(|ty| resolve_type_with_bindings(config, ty, s, cx))
        .collect::<Option<Vec<_>>>()?;
    let declaration = constraints::declaration(template, s);
    let Some(summary) = declaration.summary.clone() else {
        return reject(config, arg.1, "missing capability summary");
    };
    let syntax = declaration.syntax.clone();
    if syntax.parameters.len() != args.len() + 1 || declaration.variadic {
        return reject(config, arg.1, "constraint requires concrete type arguments");
    }
    let bindings: HashMap<String, TypeIndex> = syntax
        .parameters
        .iter()
        .skip(1)
        .map(|p| p.name.clone())
        .zip(args.iter().copied())
        .collect();
    let mut owner = s
        .file_config(template.file_id())
        .unwrap_or_else(|| config.clone())
        .worker();
    let scope = if template.file_id() != s.current_symbols().file_id() {
        s.select_file(template.file_id())
    } else {
        None
    };

    let resolved = rules::slots(
        s,
        summary.methods(),
        |s, mutable| s.get_base(DataType::Integer, 8, false).make_ref(s, mutable),
        |s, t| resolve_type_with_bindings(&mut owner, t, s, &bindings),
        |s, method, params, returns| {
            let origins = super::contract::Contract::signature(
                &method.writes,
                &method.params,
                method.return_type.as_ref().map(|r| &r.0),
                Some(method.receiver_slot),
            );
            FunctionType::declare(params, returns, false, origins, s)
        },
    );
    if let Some(scope) = scope {
        s.restore_scope(scope)
    }
    let slots = match resolved {
        Ok(slots) => slots,
        Err(message) => return reject(config, arg.1, message),
    };
    let local = &syntax.name;
    let mut name = s
        .file_config(template.file_id())
        .as_ref()
        .unwrap_or(config)
        .symbol_name(local);
    if !args.is_empty() {
        name = SymbolName::generic_instance(
            &name,
            &args.iter().map(|ty| ty.format(s)).collect::<Vec<_>>(),
        );
    }
    Some(Contract {
        template,
        args,
        name,
        slots,
    })
}
fn field(name: &str, member_type: TypeIndex) -> UnitMember {
    UnitMember {
        name: name.into(),
        member_type,
        public: false,
    }
}
pub fn pointer(ty: TypeIndex, s: &(impl TypeLookup + ?Sized)) -> Option<&Pointer> {
    if ty.is_empty() {
        return None;
    }
    match s.get_type(ty).unqualified(s) {
        CompileType::Unit(u) => u.dispatch.as_ref(),
        _ => None,
    }
}
pub fn pointer_type(
    contract: Contract,
    mutable: bool,
    policy: Option<String>,
    s: &mut dyn Resolution,
) -> TypeIndex {
    let name = rules::pointer_name(&contract.name, mutable, policy.as_deref());
    if let Some(id) = s.local_type(&name) {
        return id;
    }
    let byte = s.get_base(DataType::Integer, 8, false);
    let data = byte.make_ref(s, mutable);
    let row_name = format!("$slots<{}>", contract.name);
    let row = if let Some(id) = s.local_type(&row_name) {
        id
    } else {
        let mut row = UnitType::empty();
        row.name = row_name.clone();
        row.exported = true;
        row.members = contract.slots.clone();
        s.insert_type(row_name, CompileType::Unit(row))
    };
    let mut u = UnitType::empty();
    u.name = name.clone();
    u.exported = true;
    u.members = vec![
        field("$data", data),
        field("$slots", row.make_ref(s, false)),
    ];
    if policy.as_deref() == Some("Mem") {
        u.members.push(field(
            "$count",
            s.get_base(DataType::Integer, s.target_layout().ptr_size * 8, false),
        ));
    }
    if policy.is_some() {
        let CompileType::Unit(layout) = s.get_type(row) else {
            unreachable!()
        };
        u.deconstruct = Some(Deconstruct {
            indirect: Some((1, layout.members.len())),
            name: SymbolName::deconstruct(&name),
            members: vec![],
        });
    }
    u.dispatch = Some(Pointer {
        contract,
        mutable,
        policy,
        row,
    });
    s.insert_type(name, CompileType::Unit(u))
}
pub fn resolve_pointer(
    config: &mut Config,
    ty: &TempType,
    s: &mut dyn Resolution,
    cx: &dyn TypeContext,
    span: Span,
) -> Option<Option<TypeIndex>> {
    let (arg, mutable, owner) = match rules::pointer_syntax(ty, |p| builtin(config, p, s))? {
        Ok(parts) => parts,
        Err(message) => return Some(reject(config, span, message)),
    };
    let policy = match owner {
        Some(p) if p != "Mem" => match policy_name(config, &p, s) {
            Some(p) => Some(p),
            None => return Some(reject(config, span, "unknown resource policy")),
        },
        p => p,
    };
    Some(contract(config, arg.clone(), s, cx).map(|g| pointer_type(g, mutable, policy, s)))
}
fn policy_name(config: &Config, path: &str, s: &dyn SymbolLookup) -> Option<String> {
    if path == "Mem" {
        return Some(path.into());
    }
    Some(policy_unit(config, path, s)?.name.clone())
}
fn policy_unit<'a>(config: &Config, path: &str, s: &'a dyn SymbolLookup) -> Option<&'a UnitType> {
    let u = if let Some(i) =
        super::symbols::type_resolution::generic_unit(config, &path.to_owned(), s)
    {
        s.get_generic_unit(i)
    } else if let CompileType::Unit(u) = s.get_type(s.named_type(config, path)?).unqualified(s) {
        u
    } else {
        return None;
    };
    u.resource.as_ref()?;
    Some(u)
}
pub fn tables(config: &mut Config, s: &mut dyn Resolution, globals: Vec<TempVar>) -> Vec<TempVar> {
    let mut ordinary = vec![];
    for g in globals {
        match rules::declaration(&g, |p| builtin(config, p, s)) {
            None => ordinary.push(g),
            Some(Err(reason)) => {
                reject::<()>(config, g.name_span, reason);
            }
            Some(Ok(declaration)) => {
                let name = config.symbol_name(&g.name);
                if let Some(table) = rules::build(
                    &mut Host { config, s },
                    &name,
                    declaration,
                    g.exported,
                    g.initializer.1,
                ) {
                    s.edit_symbols().store_dispatch_table(name, table);
                }
            }
        }
    }
    ordinary
}

struct Host<'a> {
    config: &'a mut Config,
    s: &'a mut dyn Resolution,
}

impl rules::Host<GenericIndex, TypeIndex, InterfaceIndex> for Host<'_> {
    fn reject(&mut self, span: Span, reason: String) {
        reject::<()>(self.config, span, reason);
    }
    fn policy(&self, path: &str) -> Option<String> {
        policy_name(self.config, path, self.s)
    }
    fn writable(&self, path: &str) -> Option<bool> {
        let unit = policy_unit(self.config, path, self.s)?;
        match self
            .s
            .get_type(unit.members[0].member_type)
            .unqualified(self.s)
        {
            CompileType::Ref(r) => Some(r.mut_base),
            CompileType::Generic(_) => Some(true),
            _ => None,
        }
    }
    fn resolve(&mut self, ty: Spanned<TempType>) -> Option<TypeIndex> {
        resolve_type_with_bindings(
            self.config,
            ty,
            self.s,
            &HashMap::<String, TypeIndex>::new(),
        )
    }
    fn contract(&mut self, arg: Spanned<TempType>) -> Option<Contract> {
        contract(
            self.config,
            arg,
            self.s,
            &HashMap::<String, TypeIndex>::new(),
        )
    }
    fn format(&self, ty: TypeIndex) -> String {
        ty.format(self.s)
    }
    fn methods(
        &mut self,
        id: GenericIndex,
        args: &[TypeIndex],
        span: Span,
    ) -> Result<Vec<InterfaceIndex>, String> {
        capability::prove_methods(self.config, self.s, id, args, span)
    }
    fn check_send(&mut self, types: Vec<(TypeIndex, Span)>) -> Option<()> {
        check_send(self.config, self.s, types).ok()
    }
}

pub fn check_send(
    config: &mut Config,
    symbols: &dyn SymbolLookup,
    mut pending: Vec<(TypeIndex, Span)>,
) -> Result<(), mlc_elir::ElirError> {
    while let Some((ty, span)) = pending.pop() {
        if let Some(name) = ty.non_send_resource(symbols) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::ThreadLocalValue { name }),
                span,
            );
            return Err(mlc_elir::ElirError { span });
        }
    }
    Ok(())
}

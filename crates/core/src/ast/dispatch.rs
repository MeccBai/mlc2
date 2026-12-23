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
use crate::{
    diagnostic::error::{CompileError, IllegalUseError},
    parser::out::{Span, Spanned, TempCallee, TempExpr, TempPath, TempType, TempVar},
};
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contract {
    pub template: GenericIndex,
    pub args: Vec<TypeIndex>,
    pub name: String,
    pub slots: Vec<UnitMember>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pointer {
    pub contract: Contract,
    pub mutable: bool,
    pub policy: Option<String>,
    pub row: TypeIndex,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    pub concrete: TypeIndex,
    pub methods: Vec<InterfaceIndex>,
    pub resource: Option<TypeIndex>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Table {
    pub exported: bool,
    pub contract: Contract,
    pub rows: Vec<Row>,
    pub policy: Option<String>,
}

fn reject<T>(config: &mut Config, span: Span, name: impl Into<String>) -> Option<T> {
    config.submit_error(
        CompileError::IllegalUse(IllegalUseError::InvalidDispatch {
            reason: name.into(),
        }),
        span,
    );
    None
}
pub(crate) fn builtin(config: &Config, path: &TempPath, s: &dyn Resolution) -> Option<Builtin> {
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
    let mut slots = Vec::new();
    let mut owner = s
        .file_config(template.file_id())
        .unwrap_or_else(|| config.clone())
        .worker();
    let scope = if template.file_id() != s.local().types.file_id() {
        s.select_file(template.file_id())
    } else {
        None
    };
    let resolved = (|| {
        for method in summary.methods() {
            if !method.receiver.present() || method.receiver.owned() {
                return Err("a virtual method must borrow its receiver with $self or $mut self");
            }
            let byte = s.get_base(DataType::Integer, 8, false);
            let mut params = vec![byte.make_ref(s, method.receiver.mutable())];
            for p in &method.params {
                let t = p.ty.clone().ok_or("missing virtual parameter type")?;
                params.push(
                    resolve_type_with_bindings(&mut owner, t, s, &bindings)
                        .ok_or("virtual method needs concrete parameter types")?,
                );
            }
            let returns = match method.return_type.clone() {
                Some(t) => Some(
                    resolve_type_with_bindings(&mut owner, t, s, &bindings)
                        .ok_or("virtual method needs a concrete return type")?,
                ),
                None => None,
            };
            let origins = super::contract::Contract::signature(
                &method.params,
                method.return_type.as_ref().map(|r| &r.0),
                Some(method.receiver_slot),
            );
            let ty = FunctionType::declare(params, returns, false, origins, s);
            slots.push(field(&method.name, ty));
        }
        Ok(())
    })();
    if let Some(scope) = scope {
        s.restore_scope(scope)
    }
    if let Err(message) = resolved {
        return reject(config, arg.1, message);
    }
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
impl Pointer {
    pub fn accepts(&self, src: &Self) -> bool {
        self.contract.template == src.contract.template
            && self.contract.name == src.contract.name
            && (!self.mutable || src.mutable)
            && (self.policy.is_none()
                || (self.policy == src.policy
                    && (self.mutable == src.mutable || self.policy.as_deref() == Some("Mem"))))
    }
}
pub(crate) fn pointer_type(
    contract: Contract,
    mutable: bool,
    policy: Option<String>,
    s: &mut dyn Resolution,
) -> TypeIndex {
    let mut name = format!(
        "std::meta::{}<{}>",
        if mutable { "VMutPtr" } else { "VPtr" },
        contract.name
    );
    if let Some(p) = &policy {
        name = format!("res<{p},{name}>");
    }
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
pub(crate) fn resolve_pointer(
    config: &mut Config,
    ty: &TempType,
    s: &mut dyn Resolution,
    cx: &dyn TypeContext,
    span: Span,
) -> Option<Option<TypeIndex>> {
    let (ty, owner) = match ty {
        TempType::Resource { inner } => match &inner.0 {
            TempType::Generic { base, args }
                if args.len() == 1
                    && !matches!(
                        builtin(config, base, s),
                        Some(Builtin::VPtr | Builtin::VMutPtr)
                    ) =>
            {
                (&args[0].0, Some(base.segments.join("::")))
            }
            _ => (&inner.0, Some("Mem".into())),
        },
        _ => (ty, None),
    };
    let TempType::Generic { base, args } = ty else {
        return None;
    };
    let mutable = match builtin(config, base, s)? {
        Builtin::VPtr => false,
        Builtin::VMutPtr => true,
        _ => return None,
    };
    if args.len() != 1 {
        return Some(reject(config, span, "expected one generic constraint"));
    }
    let policy = match owner {
        Some(p) if p != "Mem" => match policy_name(config, &p, s) {
            Some(p) => Some(p),
            None => return Some(reject(config, span, "unknown resource policy")),
        },
        p => p,
    };
    Some(contract(config, args[0].clone(), s, cx).map(|g| pointer_type(g, mutable, policy, s)))
}
fn policy_name(config: &Config, path: &str, s: &dyn Resolution) -> Option<String> {
    if path == "Mem" {
        return Some(path.into());
    }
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
    Some(u.name.clone())
}
pub(crate) fn tables(
    config: &mut Config,
    s: &mut dyn Resolution,
    globals: Vec<TempVar>,
) -> Vec<TempVar> {
    let mut ordinary = vec![];
    for g in globals {
        let call = match &g.initializer.0 {
            TempExpr::Call {
                callee: TempCallee::GenericPath { path, args },
                args: values,
            } if values.is_empty() => Some((path, Some(args.clone()))),
            TempExpr::Call {
                callee: TempCallee::Expr(expr),
                args,
            } if matches!(expr.0, TempExpr::Path(_)) => {
                let TempExpr::Path(path) = &expr.0 else {
                    unreachable!()
                };
                Some((
                    path,
                    args.iter()
                        .map(|(arg, at)| match arg {
                            TempExpr::Path(p) => Some((TempType::Path(p.clone()), *at)),
                            _ => None,
                        })
                        .collect(),
                ))
            }
            _ => None,
        };
        if let Some((path, args)) = call
            && let Some(kind @ (Builtin::VTable | Builtin::ResVTable)) = builtin(config, path, s)
        {
            let Some(args) = args else {
                reject::<()>(config, g.name_span, "expected type arguments");
                continue;
            };
            if g.value_type != mlc_syntax::ValueType::Constant || g.ty.is_some() {
                reject::<()>(
                    config,
                    g.name_span,
                    "tables require an inferred global const",
                );
                continue;
            }
            let name = config.symbol_name(&g.name);
            if let Some(table) = build(
                config,
                s,
                &name,
                &args,
                kind == Builtin::ResVTable,
                g.exported,
                g.initializer.1,
            ) {
                s.local_mut().declarations_mut().tables.insert(name, table);
            }
        } else {
            ordinary.push(g)
        }
    }
    ordinary
}
fn build(
    config: &mut Config,
    s: &mut dyn Resolution,
    name: &str,
    args: &[Spanned<TempType>],
    owned: bool,
    exported: bool,
    span: Span,
) -> Option<Table> {
    let cx = HashMap::<String, TypeIndex>::new();
    if args.len() < 2 + owned as usize {
        return reject(config, span, "expected a constraint and concrete types");
    }
    let policy = if owned {
        let TempType::Path(p) = &args[0].0 else {
            return reject(config, args[0].1, "expected a resource policy");
        };
        let Some(n) = policy_name(config, &p.segments.join("::"), s) else {
            return reject(config, args[0].1, "unknown resource policy");
        };
        Some(n)
    } else {
        None
    };
    let contract = contract(config, args[owned as usize].clone(), s, &cx)?;
    let mut rows: Vec<Row> = vec![];
    for (ty, at) in &args[1 + owned as usize..] {
        let concrete = resolve_type_with_bindings(config, (ty.clone(), *at), s, &cx)?;
        if rows.iter().any(|r| r.concrete == concrete) {
            return reject(
                config,
                *at,
                format!(
                    "type `{}` appears more than once in table `{name}`",
                    concrete.format(s)
                ),
            );
        }
        let mut actuals = vec![concrete];
        actuals.extend_from_slice(&contract.args);
        let methods = match capability::prove_methods(config, s, contract.template, &actuals, *at) {
            Ok(methods) if methods.len() == contract.slots.len() => methods,
            Ok(_) => return reject(config, *at, "inconsistent virtual slot count"),
            Err(reason) => return reject(config, *at, reason),
        };
        let resource = if owned {
            let TempType::Path(p) = &args[0].0 else {
                unreachable!()
            };
            let mutable = if policy.as_deref() == Some("Mem") {
                true
            } else {
                let path = p.segments.join("::");
                let unit = if let Some(i) =
                    super::symbols::type_resolution::generic_unit(config, &path, s)
                {
                    s.get_generic_unit(i)
                } else if let CompileType::Unit(u) =
                    s.get_type(s.named_type(config, &path)?).unqualified(s)
                {
                    u
                } else {
                    unreachable!()
                };
                match s.get_type(unit.members[0].member_type).unqualified(s) {
                    CompileType::Ref(r) => r.mut_base,
                    CompileType::Generic(_) => true,
                    _ => return reject(config, *at, "expected a reference resource"),
                }
            };
            let handle = TempType::Reference {
                inner: Box::new((ty.clone(), *at)),
                mutable,
            };
            let inner = TempType::Generic {
                base: p.clone(),
                args: vec![(handle, *at)],
            };
            Some(resolve_type_with_bindings(
                config,
                (
                    TempType::Resource {
                        inner: Box::new((inner, *at)),
                    },
                    *at,
                ),
                s,
                &cx,
            )?)
        } else {
            None
        };
        let mut send = vec![(concrete, *at)];
        if let Some(id) = resource {
            send.push((id, *at));
        }
        super::linear::build::call::check_send(config, s, send).ok()?;
        rows.push(Row {
            name: format!("$row.{name}.{}", rows.len()),
            concrete,
            methods,
            resource,
        });
    }
    Some(Table {
        exported,
        contract,
        policy,
        rows,
    })
}

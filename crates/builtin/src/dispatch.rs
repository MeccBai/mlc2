//! Explicit virtual tables, ownership checks, and erased pointer lowering.
//! Type identities stay opaque. The caller resolves names and proves capabilities.
use crate::Builtin;
use mlc_core::{
    CompileType, Lookup, Model, UnitMember,
    ir::{self, ExprResult, OperandInput, OperandSource, VariableId},
};
use mlc_syntax::{
    operators::Operator,
    parser::out::{
        Span, Spanned, TempCallee, TempExpr, TempInterfaceSymbol, TempPath, TempType, TempVar,
    },
};

pub use mlc_core::dispatch::{Contract, Pointer, Row, Table};
pub fn pointer_name(contract: &str, mutable: bool, policy: Option<&str>) -> String {
    let kind = if mutable { "VMutPtr" } else { "VPtr" };
    let name = format!("std::meta::{kind}<{contract}>");
    match policy {
        Some(policy) => format!("res<{policy},{name}>"),
        None => name,
    }
}

pub fn pointer_syntax<'a>(
    ty: &'a TempType,
    mut builtin: impl FnMut(&TempPath) -> Option<Builtin>,
) -> Option<Result<(&'a Spanned<TempType>, bool, Option<String>), &'static str>> {
    let (ty, owner) = match ty {
        TempType::Resource { inner } => match &inner.0 {
            TempType::Generic { base, args }
                if args.len() == 1
                    && !matches!(builtin(base), Some(Builtin::VPtr | Builtin::VMutPtr)) =>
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
    let mutable = match builtin(base)? {
        Builtin::VPtr => false,
        Builtin::VMutPtr => true,
        _ => return None,
    };
    if args.len() != 1 {
        return Some(Err("expected one generic constraint"));
    }
    Some(Ok((&args[0], mutable, owner)))
}

pub struct Declaration {
    pub args: Vec<Spanned<TempType>>,
    pub owned: bool,
}

pub fn declaration(
    g: &TempVar,
    builtin: impl FnOnce(&TempPath) -> Option<Builtin>,
) -> Option<Result<Declaration, &'static str>> {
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

    let (path, args) = call?;
    let kind @ (Builtin::VTable | Builtin::ResVTable) = builtin(path)? else {
        return None;
    };
    let Some(args) = args else {
        return Some(Err("expected type arguments"));
    };
    if g.value_type != mlc_syntax::ValueType::Constant || g.ty.is_some() {
        return Some(Err("tables require an inferred global const"));
    }
    Some(Ok(Declaration {
        args,
        owned: kind == Builtin::ResVTable,
    }))
}

pub fn slots<'a, I, H: ?Sized>(
    host: &mut H,
    methods: impl Iterator<Item = &'a TempInterfaceSymbol>,
    mut receiver: impl FnMut(&mut H, bool) -> I,
    mut resolve: impl FnMut(&mut H, Spanned<TempType>) -> Option<I>,
    mut declare: impl FnMut(&mut H, &TempInterfaceSymbol, Vec<I>, Option<I>) -> I,
) -> Result<Vec<UnitMember<I>>, &'static str> {
    let mut slots = vec![];
    for method in methods {
        if !method.receiver.present() || method.receiver.owned() {
            return Err("a virtual method must borrow its receiver with $self or $mut self");
        }
        let mut params = vec![receiver(host, method.receiver.mutable())];
        for p in &method.params {
            let t = p.ty.clone().ok_or("missing virtual parameter type")?;
            params.push(resolve(host, t).ok_or("virtual method needs concrete parameter types")?);
        }
        let returns = method
            .return_type
            .clone()
            .map(|t| resolve(host, t).ok_or("virtual method needs a concrete return type"))
            .transpose()?;
        let ty = declare(host, method, params, returns);
        slots.push(UnitMember {
            name: method.name.clone(),
            member_type: ty,
            public: false,
        });
    }
    Ok(slots)
}

pub trait Host<G, I, M> {
    fn reject(&mut self, span: Span, reason: String);
    fn policy(&self, path: &str) -> Option<String>;
    fn writable(&self, path: &str) -> Option<bool>;
    fn resolve(&mut self, ty: Spanned<TempType>) -> Option<I>;
    fn contract(&mut self, arg: Spanned<TempType>) -> Option<Contract<G, I>>;
    fn format(&self, ty: I) -> String;
    fn methods(&mut self, template: G, args: &[I], span: Span) -> Result<Vec<M>, String>;
    fn check_send(&mut self, types: Vec<(I, Span)>) -> Option<()>;
}

pub fn build<G: Copy, I: Copy + Eq, M>(
    host: &mut dyn Host<G, I, M>,
    name: &str,
    declaration: Declaration,
    exported: bool,
    span: Span,
) -> Option<Table<G, I, M>> {
    let Declaration { args, owned } = declaration;
    if args.len() < 2 + owned as usize {
        host.reject(span, "expected a constraint and concrete types".into());
        return None;
    }
    let policy = if owned {
        let TempType::Path(p) = &args[0].0 else {
            host.reject(args[0].1, "expected a resource policy".into());
            return None;
        };
        let Some(n) = host.policy(&p.segments.join("::")) else {
            host.reject(args[0].1, "unknown resource policy".into());
            return None;
        };
        Some(n)
    } else {
        None
    };
    let contract = host.contract(args[owned as usize].clone())?;
    let mut rows: Vec<Row<I, M>> = vec![];
    for (ty, at) in &args[1 + owned as usize..] {
        let concrete = host.resolve((ty.clone(), *at))?;
        if rows.iter().any(|r| r.concrete == concrete) {
            host.reject(
                *at,
                format!(
                    "type `{}` appears more than once in table `{name}`",
                    host.format(concrete)
                ),
            );
            return None;
        }
        let mut actuals = vec![concrete];
        actuals.extend_from_slice(&contract.args);
        let methods = match host.methods(contract.template, &actuals, *at) {
            Ok(methods) if methods.len() == contract.slots.len() => methods,
            Ok(_) => {
                host.reject(*at, "inconsistent virtual slot count".into());
                return None;
            }
            Err(reason) => {
                host.reject(*at, reason);
                return None;
            }
        };
        let resource = if owned {
            let TempType::Path(p) = &args[0].0 else {
                unreachable!()
            };
            let mutable = if policy.as_deref() == Some("Mem") {
                true
            } else {
                let Some(mutable) = host.writable(&p.segments.join("::")) else {
                    host.reject(*at, "expected a reference resource".into());
                    return None;
                };
                mutable
            };
            let handle = TempType::Reference {
                inner: Box::new((ty.clone(), *at)),
                mutable,
            };
            let inner = TempType::Generic {
                base: p.clone(),
                args: vec![(handle, *at)],
            };

            Some(host.resolve((
                TempType::Resource {
                    inner: Box::new((inner, *at)),
                },
                *at,
            ))?)
        } else {
            None
        };
        let mut send = vec![(concrete, *at)];
        if let Some(id) = resource {
            send.push((id, *at));
        }
        host.check_send(send)?;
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

pub fn pack<M: ir::Model>(
    mut data: OperandInput<M>,
    owner: M::TypeIndex,
    target: M::TypeIndex,
    fields: &[UnitMember<M::TypeIndex>],
    row_ty: M::TypeIndex,
    row: String,
    at: Span,
    span: Span,
    owned: bool,
) -> OperandSource<M> {
    let slots = fields[1].member_type;
    let id = VariableId {
        name: row,
        ty: row_ty,
        declaration: at,
        constant: true,
    };
    let global = OperandSource::Result {
        value: ExprResult::Global { id, span: at },
        span: at,
    };
    let extra = OperandInput {
        source: OperandSource::Unary {
            op: Operator::AddressOf,
            input: Box::new(global),
            ty: slots,
            span: at,
        },
        target: Some(slots),
        transfer: None,
    };
    if owned {
        let mut moved = vec![(0, fields[0].member_type)];
        if let Some(count) = fields.get(2) {
            moved.push((1, count.member_type));
        }
        OperandSource::Repack {
            source: Box::new(data),
            owner,
            target,
            reborrow: None,
            fields: moved,
            extra: Some(Box::new(extra)),
            span,
        }
    } else {
        data.target = Some(fields[0].member_type);
        OperandSource::Aggregate {
            owner: target,
            structure: true,
            values: vec![data, extra],
            span,
        }
    }
}

fn slot<I: Copy>(members: &[UnitMember<I>], name: &str) -> Result<(usize, I), &'static str> {
    members
        .iter()
        .enumerate()
        .find(|(_, m)| m.name == name)
        .map(|(slot, m)| (slot, m.member_type))
        .ok_or("method is not part of the dispatch constraint")
}

pub enum CallError {
    UnknownMethod(&'static str),
    ReadOnly,
}

/// A bound call uses the first argument of the slot as its erased receiver.
pub struct Method<I, F> {
    pub signature: F,
    pub params: Vec<I>,
    pub data: I,
    pub mutable: bool,
    pub table: I,
    pub row: I,
    pub slot: usize,
    pub method: I,
}

pub fn member<T: Model>(
    types: &(impl Lookup<T> + ?Sized),
    owner: T::TypeIndex,
    pointer: &Pointer<T::GenericIndex, T::TypeIndex>,
    name: &str,
) -> Result<Method<T::TypeIndex, T::FuncIndex>, CallError> {
    let CompileType::Unit(u) = types.get_type(owner).unqualified(types) else {
        unreachable!()
    };
    let table = T::unit(u).members[1].member_type;
    let row = pointer.row;
    let CompileType::Unit(layout) = types.get_type(row) else {
        unreachable!()
    };
    let (slot, method) = slot(T::unit(layout).members, name).map_err(CallError::UnknownMethod)?;
    let CompileType::Function(f) = types.get_type(method) else {
        unreachable!()
    };
    let data = f.params[0];
    let mutable = matches!(types.get_type(data), CompileType::Ref(r) if r.mut_base);
    if mutable && !pointer.mutable {
        return Err(CallError::ReadOnly);
    }
    Ok(Method {
        signature: f.signature,
        params: f.params[1..].to_vec(),
        data,
        mutable,
        table,
        row,
        slot,
        method,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pointer(policy: Option<&str>, mutable: bool) -> Pointer<u32, u32> {
        Pointer {
            contract: Contract {
                template: 12,
                args: vec![1],
                name: "test::Read<i32>".into(),
                slots: vec![],
            },
            mutable,
            row: 1,
            policy: policy.map(str::to_owned),
        }
    }

    #[test]
    fn pointer_conversion_requires_matching_contract_and_never_upgrades() {
        let owned = pointer(Some("Mem"), true);
        let read = pointer(None, false);
        assert!(read.accepts(&owned));
        assert!(!owned.accepts(&read));
        assert!(!pointer(None, true).accepts(&read));
        let mut other = read.clone();
        other.contract.name = "test::Read<i64>".into();
        assert!(!other.accepts(&owned));
        other.contract.name = read.contract.name.clone();
        other.contract.template = 13;
        assert!(!other.accepts(&owned));
    }

    #[test]
    fn only_mem_can_downgrade_mutability_while_retaining_ownership() {
        assert!(pointer(Some("Mem"), false).accepts(&pointer(Some("Mem"), true)));
        assert!(!pointer(Some("File"), false).accepts(&pointer(Some("File"), true)));
        assert!(!pointer(Some("File"), false).accepts(&pointer(Some("Mem"), false)));
    }

    #[test]
    fn slot_offsets_follow_declaration_order() {
        let slots = ["write", "append", "read"].map(|name| UnitMember {
            name: name.into(),
            member_type: 17,
            public: false,
        });
        assert_eq!(slot(&slots, "append"), Ok((1, 17)));
        assert_eq!(slot(&slots, "write"), Ok((0, 17)));
        assert!(slot(&slots, "remove").is_err());
    }
}

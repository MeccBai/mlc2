use super::*;
use crate::ast::{
    builtins::Builtin,
    dispatch::{Table, pointer, pointer_type},
    linear::VariableId,
    types::CompileType,
};
use crate::parser::out::TempPath;

fn invalid(config: &mut Config, span: Span, name: &str) -> EirError {
    illegal(
        config,
        IllegalUseError::InvalidDispatch {
            reason: name.to_owned(),
        },
        span,
    )
}
fn lookup<'a>(config: &Config, path: &TempPath, s: &'a dyn Resolution) -> Option<&'a Table> {
    let path = path.segments.join("::");
    let path = s.using_target(config, &path).unwrap_or(path);
    let local = &s.local().tables;
    if let Some(t) = local
        .get(&config.symbol_name(&path))
        .or_else(|| local.get(&path))
    {
        return Some(t);
    }
    let file = s.declaration_file(&path)?;
    if !s.imports_file(file) {
        return None;
    }
    s.table(file).tables.get(&path).filter(|t| t.exported)
}

pub(super) fn construct(
    config: &mut Config,
    kind: Builtin,
    args: Vec<Spanned<TempExpr>>,
    span: Span,
    s: &mut dyn Resolution,
    cx: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let Ok([(TempExpr::Path(path), at), arg]) = <[_; 2]>::try_from(args) else {
        return Err(invalid(config, span, "expected a table and a reference"));
    };
    let table = lookup(config, &path, s)
        .ok_or_else(|| invalid(config, at, "unknown or inaccessible dispatch table"))?
        .clone();
    let owned = kind == Builtin::ResVPtr;
    if owned != table.policy.is_some() {
        return Err(invalid(
            config,
            at,
            if owned {
                "ResVPtr requires a ResVTable"
            } else {
                "a resource table requires ResVPtr"
            },
        ));
    }
    let arg_span = arg.1;
    let value = resolve(config, arg, s, cx)?;
    let owner = value.ty;
    if owner.is_empty() {
        return Err(invalid(config, arg_span, "expected a reference"));
    }
    let mem = table.policy.as_deref() == Some("Mem");
    let handle = match s.get_type(owner).unqualified(s) {
        CompileType::Unit(u) if owned && !mem && u.resource.is_some() => u.members[0].member_type,
        _ => owner,
    };
    let CompileType::Ref(r) = s.get_type(handle).unqualified(s) else {
        return Err(invalid(config, arg_span, "expected a reference"));
    };
    if r.level != 1 {
        return Err(invalid(
            config,
            arg_span,
            "expected a reference to a concrete value, not a nested reference",
        ));
    }
    if r.ownership != mem {
        return Err(invalid(
            config,
            arg_span,
            if mem {
                "this table requires a resource owned by Mem"
            } else {
                "expected a borrowed reference, found a Mem resource"
            },
        ));
    }
    if kind == Builtin::VMutPtr && !r.mut_base {
        return Err(invalid(
            config,
            arg_span,
            "VMutPtr requires a writable reference (use @mut)",
        ));
    }
    let mutable = kind == Builtin::VMutPtr || (owned && r.mut_base);
    let row = table
        .rows
        .iter()
        .find(|row| {
            row.concrete == r.base.unqualified_index(s)
                && (mem || !owned || row.resource == Some(owner.unqualified_index(s)))
        })
        .ok_or_else(|| invalid(config, arg_span, "type or policy not in this table"))?;
    let target = pointer_type(table.contract, mutable, table.policy, s);
    let CompileType::Unit(u) = s.get_type(target) else {
        unreachable!()
    };
    let slots = u.members[1].member_type;
    let row_ty = u.dispatch.as_ref().unwrap().row;
    let id = VariableId {
        name: row.name.clone(),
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
    let mut data = value.into_input(arg_span)?;
    let source = if owned {
        data.transfer = super::super::operands::transfer(&data.source, owner, Some(owner), s);
        let mut fields = vec![(0, u.members[0].member_type)];
        if mem {
            fields.push((1, u.members[2].member_type));
        }
        OperandSource::Repack {
            source: Box::new(data),
            owner,
            target,
            reborrow: None,
            fields,
            extra: Some(Box::new(extra)),
            span,
        }
    } else {
        data.target = Some(u.members[0].member_type);
        OperandSource::Aggregate {
            owner: target,
            structure: true,
            values: vec![data, extra],
            span,
        }
    };
    Ok(ResolvedOperand::value(source, target))
}

pub(super) fn member(
    config: &mut Config,
    base: ResolvedOperand,
    name: &str,
    args: Vec<Spanned<TempExpr>>,
    span: Span,
    s: &mut dyn Resolution,
    cx: Option<&StatementContext>,
) -> Result<ResolvedOperand, EirError> {
    let owner = base.ty;
    let p = pointer(owner, s).unwrap();
    let row = p.row;
    let CompileType::Unit(u) = s.get_type(owner).unqualified(s) else {
        unreachable!()
    };
    let table = u.members[1].member_type;
    let CompileType::Unit(layout) = s.get_type(row) else {
        unreachable!()
    };
    let (slot, m) = layout
        .members
        .iter()
        .enumerate()
        .find(|(_, m)| m.name == name)
        .ok_or_else(|| {
            invalid(
                config,
                span,
                "method is not part of the dispatch constraint",
            )
        })?;
    let method = m.member_type;
    let CompileType::Function(f) = s.get_type(method) else {
        unreachable!()
    };
    let signature = f.signature;
    let data = f.params[0];
    let params = f.params[1..].to_vec();
    let mutable = matches!(s.get_type(data),CompileType::Ref(r) if r.mut_base);
    if mutable && !p.mutable {
        return Err(illegal(config, IllegalUseError::InvalidAssignment, span));
    }
    // Reuse ordinary indirect call checking, substituting the projected receiver.
    let mut arguments = vec![(
        span,
        ResolvedOperand::value(base.into_input(span)?.source, data),
    )];
    let (args, effects) = call::arguments(config, args, &params, s, cx)?;
    arguments.extend(args);
    let target = call::IndirectTarget::Bound {
        owner,
        data,
        mutable,
        table,
        row,
        slot,
        method,
    };
    call::finish(
        config,
        signature,
        Some(target),
        (arguments, effects),
        false,
        span,
        s,
        cx,
    )
}

use super::*;
use crate::ast::symbols::SymbolLookup;
use crate::ast::{
    builtins::Builtin,
    dispatch::{Table, pointer, pointer_type},
    types::{CompileType, CompilerTypes},
};
use crate::parser::out::TempPath;
use mlc_builtin::dispatch as rules;

fn invalid(config: &mut Config, span: Span, name: &str) -> ElirError {
    illegal(
        config,
        IllegalUseError::InvalidDispatch {
            reason: name.to_owned(),
        },
        span,
    )
}
fn lookup<'a>(config: &Config, path: &TempPath, s: &'a dyn SymbolLookup) -> Option<&'a Table> {
    let path = path.segments.join("::");
    let path = s.using_target(config, &path).unwrap_or(path);
    let local = s.current_symbols().dispatch_tables();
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
    s.symbols_in(file)
        .dispatch_tables()
        .get(&path)
        .filter(|t| t.exported)
}

pub(super) fn construct(
    config: &mut Config,
    kind: Builtin,
    args: Vec<crate::Input<'_>>,
    span: Span,
    s: &mut dyn Resolution,
    cx: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, ElirError> {
    let mut malformed = || invalid(config, span, "expected a table and a reference");
    let [(expr, at), arg] = <[_; 2]>::try_from(args).map_err(|_| malformed())?;
    let path = expr.path().ok_or_else(malformed)?;
    let table = lookup(config, path, s)
        .ok_or_else(|| invalid(config, at, "unknown or inaccessible dispatch table"))?
        .clone();
    let owned = kind == Builtin::ResVPtr;

    table
        .check_kind(kind)
        .map_err(|message| invalid(config, at, message))?;
    let arg_span = arg.1;
    let value = resolve(config, arg, s, cx)?;
    let owner = value.ty;
    let (mutable, row) = table
        .select::<CompilerTypes>(kind, owner, s, |i| i.unqualified_index(s))
        .map_err(|msg| invalid(config, arg_span, msg))?;
    let target = pointer_type(table.contract, mutable, table.policy, s);
    let CompileType::Unit(u) = s.get_type(target) else {
        unreachable!()
    };

    let mut data = value.into_input(arg_span)?;
    if owned {
        data.transfer = super::super::operands::transfer(&data.source, owner, Some(owner), s);
    }
    let source = rules::pack(
        data,
        owner,
        target,
        &u.members,
        u.dispatch.as_ref().unwrap().row,
        row,
        at,
        span,
        owned,
    );
    Ok(ResolvedOperand::value(source, target))
}

pub(super) fn member(
    config: &mut Config,
    base: ResolvedOperand,
    name: &str,
    args: Vec<crate::Input<'_>>,
    span: Span,
    s: &mut dyn Resolution,
    cx: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, ElirError> {
    let owner = base.ty;
    let p = pointer(owner, s).unwrap();
    let rules::Method {
        signature,
        params,
        data,
        mutable,
        table,
        row,
        slot,
        method,
    } = rules::member::<CompilerTypes>(s, owner, p, name).map_err(|error| match error {
        rules::CallError::UnknownMethod(msg) => invalid(config, span, msg),
        rules::CallError::ReadOnly => illegal(config, IllegalUseError::InvalidAssignment, span),
    })?;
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

use super::*;
use mlc_semantic::ast::builtins::is_macro_symbol;

// Resolve at the definition site, before Pack parsing and argument substitution.
pub(super) fn normalize(
    plan: &MacroContext<'_>,
    modules: &mut HashMap<usize, TempModule>,
) -> HashSet<usize> {
    let mut exported = HashMap::<usize, HashMap<String, String>>::new();
    let mut owners = HashSet::new();
    for &id in &plan.order {
        let target = &plan.targets[id];
        let direct = target.visible_imports.iter().any(|&i| {
            matches!(
                plan.targets[i].input,
                TargetInput::Builtin(BuiltinModule::Meta)
            )
        });
        let mut names: HashMap<String, String> = target
            .visible_imports
            .iter()
            .filter_map(|i| exported.get(i))
            .flat_map(|m| m.clone())
            .collect();
        let module = modules.get_mut(&id).unwrap();
        // Only authorize paths reached through a visible import or published alias.
        loop {
            let before = names.len();
            for (item, _) in module.iter_mut() {
                let TempGlobalStmt::Using(a) = item else {
                    continue;
                };
                let TempType::Path(p) = &a.target.0 else {
                    continue;
                };
                let key = format!("{}::{}", target.module_name, a.name);
                let Some(terminal) = target.usings.get(&key) else {
                    continue;
                };
                if !terminal
                    .strip_prefix("std::meta::")
                    .is_some_and(is_macro_symbol)
                {
                    continue;
                };
                let raw = p.segments.join("::");
                if !(direct && raw == *terminal || names.get(&raw) == Some(terminal)) {
                    continue;
                }
                a.macro_target = true;
                names.insert(a.name.clone(), terminal.clone());
                names.insert(key.clone(), terminal.clone());
                if a.visibility == TempVisibility::Export {
                    exported
                        .entry(id)
                        .or_default()
                        .insert(key, terminal.clone());
                }
            }
            if before == names.len() {
                break;
            }
        }
        if names.is_empty() {
            continue;
        }
        let used = std::cell::Cell::new(false);
        let requires_direct = std::cell::Cell::new(false);
        let expand = |p: &mut TempPath| {
            if let [std, module, name] = p.segments.as_slice()
                && std == "std"
                && module == "meta"
                && is_macro_symbol(name)
            {
                requires_direct.set(true);
            } else if let Some(name) = names.get(&p.segments.join("::")) {
                *p = path(name);
                used.set(true);
            }
        };
        let rewrite = |e: &mut TempExpr| match e {
            TempExpr::Call {
                callee: TempCallee::GenericPath { path, .. },
                ..
            }
            | TempExpr::MacroCall { path, .. } => expand(path),
            TempExpr::Call {
                callee: TempCallee::Expr(c),
                args,
            } => match &mut c.0 {
                TempExpr::Path(p) => expand(p),
                TempExpr::Member {
                    base,
                    indirect,
                    name,
                    generics,
                    ..
                } if generics.is_empty()
                    && args.len() == 1
                    && names.get(name).is_some_and(|n| n == "std::meta::replace") =>
                {
                    used.set(true);
                    *e = TempExpr::MacroMember {
                        base: base.clone(),
                        indirect: *indirect,
                        binding: Box::new(args.pop().unwrap()),
                    };
                }
                _ => {}
            },
            _ => {}
        };
        for (item, _) in module {
            match item {
                TempGlobalStmt::MacroFunc(f) => {
                    for param in &mut f.params {
                        if let Some((TempType::Path(p) | TempType::Generic { base: p, .. }, _)) =
                            &mut param.ty
                        {
                            expand(p)
                        }
                    }
                    if let Some(check) = &mut f.pre {
                        if let Some(b) = &mut check.binding {
                            substitute::rewrite_expr(&mut b.initializer, &rewrite)
                        }
                        substitute::rewrite_expr(&mut check.value, &rewrite);
                        if let Some(h) = &mut check.handler {
                            substitute::rewrite_scope(h, &rewrite)
                        }
                    }
                    substitute::rewrite_scope(&mut f.body, &rewrite);
                }
                TempGlobalStmt::Unit(u) => {
                    for (p, _) in &mut u.macro_units {
                        expand(p)
                    }
                }
                _ => {}
            }
        }
        if used.get() && !requires_direct.get() {
            owners.insert(id);
        }
    }
    owners
}

//! Expand a function-like macro call into calls to generated helpers.
use super::*;

impl Expander<'_> {
    pub(super) fn macro_func_call_expand(
        &mut self,
        node: &mut Spanned<TempExpr>,
        owner: usize,
        constants: &HashMap<String, Spanned<TempExpr>>,
        depth: usize,
    ) -> Result<(), String> {
        let span = node.1;
        let TempExpr::MacroCall { path: call, args } = &mut node.0 else {
            unreachable!("macro call expansion requires a macro call");
        };
        for arg in args.iter_mut() {
            self.expression(arg, owner, constants, depth + 1)?;
        }
        let mut name = call.segments.join("::");
        if matches!(name.as_str(), "std::ctfe::print" | "std::ctfe::println") {
            if args.len() != 1 {
                return Err(format!("{name}! expects one str argument"));
            }
            let native = if name.ends_with("println") {
                "std::ctfe::__println"
            } else {
                "std::ctfe::__print"
            };
            node.0 = TempExpr::Call {
                callee: TempCallee::Expr(Box::new(expr(native, span))),
                args: std::mem::take(args),
            };
            return Ok(());
        }
        let mut bridge_owner = None;
        if call.segments.len() == 1 {
            name = format!("{}::{name}", self.plan.targets[owner].module_name);
        }
        for _ in 0..64 {
            let Some((target, exported)) = self.aliases.get(&name) else {
                break;
            };
            if !exported
                && !name.starts_with(&format!("{}::", self.plan.targets[owner].module_name))
            {
                return Err(format!("Private macro alias {name}"));
            }
            bridge_owner = self
                .plan
                .targets
                .iter()
                .filter(|module| name.starts_with(&format!("{}::", module.module_name)))
                .max_by_key(|module| module.module_name.len())
                .map(|module| module.id);
            name = target.clone();
        }
        let def = self
            .definitions
            .get(&name)
            .cloned()
            .ok_or_else(|| format!("Unknown macro {name}!"))?;
        if def.value.receiver.is_some() {
            return Err(format!(
                "Type-bound macro {name}! requires an interface binding"
            ));
        }
        if def.owner != owner
            && (def.value.visibility != TempVisibility::Export
                || !self.visible[&owner].contains(&def.owner))
        {
            return Err(format!("Macro {name}! is not imported or exported"));
        }
        if def.value.params.is_empty() {
            return Err(format!("Macro {name}! requires an Args parameter"));
        }
        let pack = def.value.params.last().unwrap();
        let requirement = match pack.ty.as_ref().map(|ty| &ty.0) {
            Some(TempType::Path(path)) if path.segments == ["std", "meta", "Args"] => None,
            Some(TempType::Generic { base, args }) if base.segments == ["std", "meta", "Args"] => {
                let [(TempType::Path(requirement), _)] = args.as_slice() else {
                    return Err("Args expects one named generic requirement".into());
                };
                Some(requirement.clone())
            }
            _ => {
                return Err(
                    "Macro pack must have type std::meta::Args or std::meta::Args<Requirement>"
                        .into(),
                );
            }
        };
        if !self.plan.targets[def.owner].requires.iter().any(|id| {
            matches!(
                self.plan.targets[*id].input,
                TargetInput::Builtin(mlc_core::ast::builtins::BuiltinModule::Meta)
            )
        }) {
            return Err(format!(
                "Macro {name}! requires `import std::meta;` in its defining module"
            ));
        }
        let fixed = def.value.params.len() - 1;
        let type_text = |ty: &Option<Spanned<TempType>>| {
            ty.as_ref()
                .map(|(_, span)| match &self.plan.targets[def.owner].input {
                    TargetInput::Source { text, .. } => mlc_core::ast::semantic::short_name(
                        text.get(span.start..span.end).unwrap_or("?"),
                    ),
                    _ => "?".into(),
                })
                .unwrap_or_else(|| "?".into())
        };
        let signature = format!(
            "macro func {}!({}){}",
            &def.value.name,
            def.value
                .params
                .iter()
                .map(|p| format!("{}: {}", p.name, type_text(&p.ty)))
                .collect::<Vec<_>>()
                .join(", "),
            def.value
                .return_type
                .as_ref()
                .map(|ty| format!(" -> {}", type_text(&Some(ty.clone()))))
                .unwrap_or_default()
        );
        let parameters = args
            .iter()
            .enumerate()
            .map(|(i, arg)| (arg.1, def.value.params[i.min(fixed)].name.clone()))
            .collect();
        self.calls.push(MacroCallInfo {
            owner,
            span,
            signature,
            parameters,
            definition: (def.owner, def.value.name_span),
        });

        if args.len() < fixed {
            return Err(format!("Macro {name}! expects at least {fixed} arguments"));
        }
        for (i, param) in def.value.params.iter().take(fixed).enumerate() {
            if self.is_str_type(param.ty.as_ref(), def.owner) {
                constant_string(&args[i], constants).ok_or_else(|| {
                    format!(
                        "{name}!: str parameter {} requires a compile-time string",
                        param.name
                    )
                })?;
            }
        }
        self.serial += 1;
        let helper = format!("__mlc_macro_{}", self.serial);
        let mut substitutions = HashMap::new();
        let mut parameters = vec![];
        let mut generics = vec![];
        for (i, parameter) in def.value.params.iter().take(fixed).enumerate() {
            let ident = format!("__macro_arg_{i}");
            substitutions.insert(parameter.name.clone(), ident.clone());
            parameters.push(TempParam {
                environment: false,
                name: ident,
                name_span: span,
                ty: parameter.ty.clone(),
            });
        }
        let expanded_args = args.clone();
        for i in fixed..args.len() {
            let ident = format!("__macro_arg_{i}");
            let generic = format!("__MacroType{i}");
            generics.push(TempGenericParam {
                const_type: None,
                name: generic.clone(),
                name_span: span,
                constraint: requirement.clone().map(|path| (path, span)),
                allow_reference: true,
                constraint_args: vec![],
            });
            parameters.push(TempParam {
                environment: false,
                name: ident,
                name_span: span,
                ty: Some(ty(&generic, span)),
            });
        }
        let mut body = def.value.body.clone();
        if let Some((mut binding, mut check)) = def.value.pre.clone() {
            let mut values = HashMap::new();
            for (i, param) in def.value.params.iter().take(fixed).enumerate() {
                values.insert(param.name.clone(), precheck_argument(&args[i], constants));
            }
            substitute_precheck(&mut binding.initializer, &values, span);
            substitute_precheck(&mut check, &values, span);
            body.statements.insert(
                0,
                (
                    TempStmt::Precheck {
                        binding,
                        value: check,
                        function: false,
                    },
                    span,
                ),
            );
        }
        substitute_scope(&mut body, &substitutions);
        unroll(&mut body, &pack.name, fixed, args.len(), span)?;
        let mut helper_constants: HashMap<_, _> = def
            .value
            .params
            .iter()
            .take(fixed)
            .enumerate()
            .filter_map(|(i, p)| {
                if self.is_str_type(p.ty.as_ref(), def.owner) {
                    constant_string(&args[i], constants)
                        .map(|value| (format!("__macro_arg_{i}"), value))
                } else {
                    None
                }
            })
            .collect();
        for (i, param) in def.value.params.iter().take(fixed).enumerate() {
            helper_constants.insert(param.name.clone(), precheck_argument(&args[i], constants));
        }
        let reflection = self.reflection.take();
        let previous_pack = self.pack.replace((
            pack.name.clone(),
            reflection::MacroArgs::Variadic {
                first: fixed,
                caller: owner,
                arguments: args[fixed..].to_vec().into(),
                requirement: requirement.as_ref().map(|path| path.segments.join("::")),
            },
        ));
        let mut return_type = def.value.return_type.clone();
        let result = (|| {
            for parameter in &mut parameters {
                if let Some(ty) = &mut parameter.ty {
                    self.expand_array_lengths(ty, &helper_constants, def.owner)?;
                }
            }
            if let Some(ty) = &mut return_type {
                self.expand_array_lengths(ty, &helper_constants, def.owner)?;
            }
            self.scope(&mut body, def.owner, &helper_constants, depth + 1)
        })();
        self.reflection = reflection;
        self.pack = previous_pack;
        result?;
        let function = TempFunc {
            symbol: TempFuncSymbol {
                constant: false,
                visibility: TempVisibility::Export,
                name: helper.clone(),
                name_span: span,
                generics,
                params: parameters,
                return_type,
                attributes: vec![],
            },
            body: Some(body),
        };
        let mut call_owner = def.owner;
        if let Some(bridge) = bridge_owner.filter(|bridge| *bridge != def.owner) {
            let mut forwarding = function.clone();
            let arguments = forwarding
                .symbol
                .params
                .iter()
                .map(|p| expr(&p.name, span))
                .collect();
            let call = (
                TempExpr::Call {
                    callee: TempCallee::Expr(Box::new(expr(
                        &format!("{}::{helper}", self.plan.targets[def.owner].module_name),
                        span,
                    ))),
                    args: arguments,
                },
                span,
            );
            let statement = if forwarding.symbol.return_type.is_some() {
                TempStmt::Return(Some(call))
            } else {
                TempStmt::Expression(call)
            };
            forwarding.body = Some(TempScope {
                statements: vec![(statement, span)],
            });
            self.generated
                .push((bridge, TempGlobalStmt::Func(forwarding)));
            call_owner = bridge;
        }
        self.generated
            .push((def.owner, TempGlobalStmt::Func(function)));
        node.0 = TempExpr::Call {
            callee: TempCallee::Expr(Box::new(expr(
                &format!("{}::{helper}", self.plan.targets[call_owner].module_name),
                span,
            ))),
            args: expanded_args,
        };
        Ok(())
    }
}

fn unroll(
    scope: &mut TempScope,
    pack: &str,
    start: usize,
    end: usize,
    span: Span,
) -> Result<(), String> {
    let mut out = vec![];
    for (statement, location) in std::mem::take(&mut scope.statements) {
        match statement {
            TempStmt::MacroFor {
                binding,
                sequence,
                scope: body,
            } => {
                let mut source = &sequence.0;
                while let TempExpr::Group(inner) = source {
                    source = &inner.0;
                }
                if !matches!(source, TempExpr::Path(path) if path.segments.len() == 1 && path.segments[0] == pack)
                {
                    let mut body = body;
                    unroll(&mut body, pack, start, end, span)?;
                    out.push((
                        TempStmt::MacroFor {
                            binding,
                            sequence,
                            scope: body,
                        },
                        location,
                    ));
                    continue;
                }
                for i in start..end {
                    let mut expanded = body.clone();
                    substitute_scope(
                        &mut expanded,
                        &HashMap::from([(binding.0.clone(), format!("__macro_arg_{i}"))]),
                    );
                    unroll(&mut expanded, pack, start, end, span)?;
                    out.push((TempStmt::Anonymous(expanded), location));
                }
            }
            mut statement => {
                match &mut statement {
                    TempStmt::Anonymous(scope)
                    | TempStmt::Environment { scope, .. }
                    | TempStmt::While { scope, .. }
                    | TempStmt::For { scope, .. } => unroll(scope, pack, start, end, span)?,
                    TempStmt::If {
                        then_scope,
                        else_scope,
                        ..
                    } => {
                        unroll(then_scope, pack, start, end, span)?;
                        if let Some(scope) = else_scope {
                            unroll(scope, pack, start, end, span)?
                        }
                    }
                    _ => {}
                }
                out.push((statement, location));
            }
        }
    }
    scope.statements = out;
    Ok(())
}

fn substitute_precheck(
    node: &mut Spanned<TempExpr>,
    values: &HashMap<String, Spanned<TempExpr>>,
    span: Span,
) {
    match &mut node.0 {
        TempExpr::Path(path) if path.segments.len() == 1 => {
            if let Some(value) = values.get(&path.segments[0]) {
                node.0 = value.0.clone();
            }
        }
        TempExpr::Call { args, .. }
        | TempExpr::Array(args)
        | TempExpr::Init { values: args, .. }
        | TempExpr::Binary { operands: args, .. } => {
            for arg in args {
                substitute_precheck(arg, values, span);
            }
        }
        TempExpr::Group(inner)
        | TempExpr::Unary { value: inner, .. }
        | TempExpr::Member { base: inner, .. } => substitute_precheck(inner, values, span),
        _ => {}
    }
    node.1 = span;
}

fn precheck_argument(
    argument: &Spanned<TempExpr>,
    constants: &HashMap<String, Spanned<TempExpr>>,
) -> Spanned<TempExpr> {
    let mut value = argument;
    for _ in 0..64 {
        match &value.0 {
            TempExpr::Group(inner) => value = inner,
            TempExpr::Path(path) if path.segments.len() == 1 => {
                let Some(bound) = constants.get(&path.segments[0]) else {
                    break;
                };
                value = bound;
            }
            _ => break,
        }
    }
    value.clone()
}

//! Generate type-checking templates. Their checked bodies expand into the caller.
use super::*;

impl Expander<'_> {
    // A macro's condition folds in the caller. Its diagnostic still runs as
    // native host code. Pass the evaluated pre binding rather than repeating it.
    pub(super) fn diagnostic_entry(
        &mut self,
        body: &mut TempScope,
        owner: usize,
        span: Span,
        captures: Vec<(TempParam, Spanned<TempExpr>)>,
        mut generics: Vec<TempGenericParam>,
        no_warning: bool,
    ) {
        let Some((
            TempStmt::Precheck {
                check,
                diagnostic,
                function: false,
                ..
            },
            _,
        )) = body.statements.first_mut()
        else {
            return;
        };
        let Some(handler) = check.handler.take() else {
            return;
        };
        self.serial += 1;
        let name = format!(
            "{}{}",
            mlc_syntax::language::MACRO_DIAGNOSTIC_PREFIX,
            self.serial
        );
        // A runtime argument unused by the diagnostic does not have to
        // cross the CTFE boundary. Forward already resolved type arguments.
        use mlc_syntax::parser::visit::{Visit, Visitor};
        #[derive(Default)]
        struct Names(std::collections::HashSet<String>);
        impl Visitor for Names {
            fn path(&mut self, path: &TempPath) {
                if let [name] = path.segments.as_slice() {
                    self.0.insert(name.clone());
                }
            }
        }
        let mut names = Names::default();
        handler.visit(&mut names);
        let (mut params, mut args): (Vec<_>, Vec<_>) = captures
            .into_iter()
            .filter(|(p, _)| names.0.contains(&p.name))
            .unzip();
        params.visit(&mut names);
        // Bounds can reference other generic parameters.
        loop {
            let before = names.0.len();
            for param in &generics {
                if names.0.contains(&param.name) {
                    param.visit(&mut names);
                }
            }
            if before == names.0.len() {
                break;
            }
        }
        generics.retain(|g| names.0.contains(&g.name));
        let types: Vec<_> = generics.iter().map(|g| ty(&g.name, span)).collect();
        if let Some(binding) = &check.binding
            && names.0.contains(&binding.name)
        {
            let t = "__mlc_plan";
            generics.push(TempGenericParam {
                receiver_slot: None,
                specialization: None,
                name: t.into(),
                name_span: span,
                const_type: None,
                argument_owner: None,
                constraint: None,
                constraint_args: vec![],
            });
            params.push(TempParam {
                attributes: vec![],
                environment: false,
                binding: mlc_syntax::parser::out::ParamBinding::Macro,
                name: binding.name.clone(),
                name_span: span,
                ty: Some(ty(t, span)),
            });
            args.push(expr(&binding.name, span));
        }
        let no = (
            TempExpr::Literal {
                kind: TempLiteralKind::Boolean,
                text: "false".into(),
            },
            span,
        );
        let contract = TempStmt::Precheck {
            check: Box::new(TempCheck {
                span,
                binding: None,
                value: no.clone(),
                handler: Some(handler),
            }),
            diagnostic: None,
            caller: None,
            function: true,
        };
        let callee = if !types.is_empty() && types.len() < generics.len() {
            TempCallee::PartialPath {
                path: path(&name),
                args: types,
            }
        } else {
            pack::callee(&name, span, types)
        };
        let function = TempFunc {
            symbol: TempFuncSymbol {
                writes: vec![],
                primary: false,
                constant: true,
                visibility: TempVisibility::Export,
                name: name.clone(),
                name_span: span,
                generics,
                params,
                return_type: Some(ty("bool", span)),
                attributes: if no_warning {
                    vec!["no_warning".into()]
                } else {
                    vec![]
                },
            },
            body: Some(TempScope {
                origin: body.origin.clone(),
                statements: vec![(contract, span), (TempStmt::Return(Some(no)), span)],
            }),
        };
        self.generated.push((owner, TempGlobalStmt::Func(function)));
        *diagnostic = Some((TempExpr::Call { callee, args }, span));
    }

    pub(super) fn macro_func_call_expand(
        &mut self,
        node: &mut Spanned<TempExpr>,
        owner: usize,
        constants: &HashMap<String, Spanned<TempExpr>>,
        depth: usize,
    ) -> Result<(), String> {
        let span = node.1;
        let TempExpr::MacroCall {
            path: call,
            generics: explicit,
            args,
        } = &mut node.0
        else {
            unreachable!("macro call expansion requires a macro call");
        };
        for arg in args.iter_mut() {
            self.expression(arg, owner, constants, depth + 1)?;
        }
        let name = call.segments.join("::");
        let ctfe_native = match name.as_str() {
            "std::ctfe::print" => Some("std::ctfe::__print"),
            "std::ctfe::println" => Some("std::ctfe::__println"),
            "std::ctfe::error" => {
                if args.is_empty() {
                    args.push((
                        TempExpr::Literal {
                            kind: TempLiteralKind::String,
                            text: r#""Compile-time evaluation rejected""#.into(),
                        },
                        span,
                    ));
                }
                if !explicit.is_empty() || args.len() != 1 {
                    return Err(format!(
                        "{name}! expects zero arguments or one str argument"
                    ));
                }
                Some("std::ctfe::__error")
            }
            _ => None,
        };
        if let Some(native) = ctfe_native {
            if !explicit.is_empty() || args.len() != 1 {
                return Err(format!("{name}! expects one str argument"));
            }
            node.0 = TempExpr::Call {
                callee: TempCallee::Expr(Box::new(expr(native, span))),
                args: std::mem::take(args),
            };
            return Ok(());
        }
        let (name, bridge_owner) = self
            .aliases
            .resolve(self.plan.targets[owner].module_name, call)?;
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
        if !explicit.is_empty() && explicit.len() != def.value.generics.len() {
            return Err(format!(
                "Macro {name}! expects {} generic arguments",
                def.value.generics.len()
            ));
        }
        let original = self.spread_macro_args(args, owner)?;
        let pack = def.pack;
        let fixed = def.value.params.len() - usize::from(pack.is_some());
        if pack.is_none() && args.len() != fixed {
            return Err(format!("Macro {name}! expects {fixed} arguments"));
        }
        if !self.imports_meta(def.owner) {
            return Err(format!(
                "Macro {name}! requires `import std::meta;` in its defining module"
            ));
        }

        let type_text = |ty: &Option<Spanned<TempType>>| {
            ty.as_ref()
                .map(|(_, span)| match &self.plan.targets[def.owner].input {
                    TargetInput::Source { text, .. } => mlc_semantic::ast::semantic::short_name(
                        text.get(span.start..span.end).unwrap_or("?"),
                    ),
                    _ => "?".into(),
                })
                .unwrap_or_else(|| "?".into())
        };
        let signature = format!(
            "macro func{} {}!({}){}",
            if def.value.generics.is_empty() {
                String::new()
            } else {
                format!(
                    "<{}>",
                    def.value
                        .generics
                        .iter()
                        .map(TempGenericParam::dump)
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            },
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
        let helper = format!("{}{}", mlc_syntax::language::MACRO_BODY_PREFIX, self.serial);
        let mut substitutions = HashMap::new();
        let mut parameters = vec![];
        let mut generics = def.value.generics.clone();
        for (i, parameter) in def.value.params.iter().take(fixed).enumerate() {
            let ident = argument_name(i);
            substitutions.insert(parameter.name.clone(), ident.clone());
            parameters.push(TempParam {
                attributes: Vec::new(),
                environment: false,
                binding: mlc_syntax::parser::out::ParamBinding::Macro,
                name: ident,
                name_span: span,
                ty: parameter.ty.clone(),
            });
        }

        for i in fixed..args.len() {
            let ident = argument_name(i);
            let element = pack
                .as_ref()
                .unwrap()
                .parameter(i, owner, span, &mut generics);
            parameters.push(TempParam {
                attributes: Vec::new(),
                environment: false,
                binding: mlc_syntax::parser::out::ParamBinding::Macro,
                name: ident,
                name_span: span,
                ty: Some(element),
            });
        }
        let no_warning = def.value.attributes.iter().any(|a| a == "no_warning");
        let mut body = def.value.body.clone();
        if let Some(mut check) = def.value.pre.clone() {
            let mut values = HashMap::new();
            for (i, param) in def.value.params.iter().take(fixed).enumerate() {
                values.insert(
                    param.name.clone(),
                    immediate(&args[i], constants, false)?.clone(),
                );
            }
            if let Some(binding) = &mut check.binding {
                substitute_precheck(&mut binding.initializer, &values, span);
            }
            substitute_precheck(&mut check.value, &values, span);
            body.statements.insert(
                0,
                (
                    TempStmt::Precheck {
                        check: Box::new(check),
                        diagnostic: None,
                        caller: (owner != def.owner)
                            .then(|| self.plan.targets[owner].file.display().to_string()),
                        function: false,
                    },
                    span,
                ),
            );
        }
        substitute_scope(&mut body, &substitutions);
        let mut helper_constants: HashMap<_, _> = def
            .value
            .params
            .iter()
            .take(fixed)
            .enumerate()
            .filter_map(|(i, p)| {
                if self.is_str_type(p.ty.as_ref(), def.owner) {
                    constant_string(&args[i], constants)
                        .map(|value| (argument_name(i), value))
                } else {
                    None
                }
            })
            .collect();
        for (i, param) in def.value.params.iter().take(fixed).enumerate() {
            helper_constants.insert(
                param.name.clone(),
                immediate(&args[i], constants, false)?.clone(),
            );
        }
        let reflection = self.reflection.take();
        let previous_pack = self.pack.take();
        self.pack = pack.as_ref().map(|pack| {
            (
                def.value.params[fixed].name.clone(),
                reflection::MacroArgs::Variadic {
                    caller: owner,
                    types: parameters[fixed..]
                        .iter()
                        .map(|p| p.ty.clone().unwrap())
                        .collect(),
                    arguments: parameters[fixed..].iter().map(|p| p.name.clone()).collect(),
                    ty: pack.ty(),
                },
            )
        });
        let previous_site = self.call_site;
        self.call_site.get_or_insert((owner, span));
        body.origin = Some(self.origin(def.owner));
        let mut return_type = def.value.return_type.clone();
        let result = (|| {
            for parameter in &mut parameters {
                if let Some(ty) = &mut parameter.ty {
                    self.expand_type_metadata(ty, &helper_constants, def.owner)?;
                }
            }
            if let Some(ty) = &mut return_type {
                self.expand_type_metadata(ty, &helper_constants, def.owner)?;
            }
            self.scope(&mut body, def.owner, &helper_constants, depth + 1)
        })();
        self.call_site = previous_site;
        self.reflection = reflection;
        self.pack = previous_pack;
        result?;
        if def.value.pre.as_ref().is_some_and(|c| c.handler.is_some()) {
            let captures = parameters
                .iter()
                .cloned()
                .zip(
                    args.iter()
                        .map(|arg| immediate(arg, constants, false).cloned()),
                )
                .map(|(param, arg)| Ok((param, arg?)))
                .collect::<Result<Vec<_>, String>>()?;
            self.diagnostic_entry(
                &mut body,
                def.owner,
                span,
                captures,
                generics.clone(),
                no_warning,
            );
        }
        // Even a monomorphic macro must be checked on demand in its definition
        // module before the caller can splice its body. The key has no runtime value.
        if generics.is_empty() {
            generics.push(TempGenericParam {
                name: "__mlc__macro$site".into(),
                name_span: span,
                constraint: None,
                receiver_slot: None,
                specialization: None,
                const_type: None,
                argument_owner: None,
                constraint_args: vec![],
            });
            explicit.push(ty("bool", span));
        }
        let function = TempFunc {
            symbol: TempFuncSymbol {
                writes: vec![],
                primary: false,
                constant: false,
                visibility: TempVisibility::Export,
                name: helper.clone(),
                name_span: span,
                generics,
                params: parameters,
                return_type,
                attributes: if no_warning {
                    vec!["no_warning".into()]
                } else {
                    vec![]
                },
            },
            body: Some(body),
        };
        let shape = function
            .symbol
            .return_type
            .as_ref()
            .and_then(|t| self.tuple_len(t, def.owner));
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
                    callee: pack::callee(
                        &format!("{}::{helper}", self.plan.targets[def.owner].module_name),
                        span,
                        forwarding
                            .symbol
                            .generics
                            .iter()
                            .map(|g| ty(&g.name, span))
                            .collect(),
                    ),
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
                origin: None,
                statements: vec![(statement, span)],
            });
            self.generated
                .push((bridge, TempGlobalStmt::Func(forwarding)));
            call_owner = bridge;
        }
        self.generated
            .push((def.owner, TempGlobalStmt::Func(function)));
        node.0 = TempExpr::Call {
            callee: {
                let name = format!("{}::{helper}", self.plan.targets[call_owner].module_name);
                if let Some(n) = shape {
                    self.tuple_returns.insert(name.clone(), n);
                    self.helper_shapes.push((name.clone(), n));
                }
                if !explicit.is_empty()
                    && matches!(pack, Some(pack::Pack::Args(_)))
                    && args.len() > fixed
                {
                    TempCallee::PartialPath {
                        path: path(&name),
                        args: std::mem::take(explicit),
                    }
                } else {
                    pack::callee(&name, span, std::mem::take(explicit))
                }
            },
            args: original.unwrap_or_else(|| std::mem::take(args)),
        };
        Ok(())
    }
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

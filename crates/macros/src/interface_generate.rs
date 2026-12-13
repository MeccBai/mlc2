//! Generate interfaces from type-bound macros.
use super::reflection::Reflection;
use super::*;

impl Expander<'_> {
    pub(super) fn imports_meta(&self, owner: usize) -> bool {
        self.plan.targets[owner].requires.iter().any(|id| {
            matches!(
                self.plan.targets[*id].input,
                TargetInput::Builtin(mlc_core::ast::builtins::BuiltinModule::Meta)
            )
        })
    }

    pub(super) fn macro_interface_generate(
        &mut self,
        modules: &mut HashMap<usize, TempModule>,
    ) -> Result<(), String> {
        let units: HashMap<_, _> = self
            .plan
            .targets
            .iter()
            .flat_map(|target| {
                modules[&target.id]
                    .iter()
                    .filter_map(move |(item, _)| match item {
                        TempGlobalStmt::Unit(unit) => Some((
                            format!("{}::{}", target.module_name, unit.name),
                            unit.clone(),
                        )),
                        _ => None,
                    })
            })
            .collect();
        let mut groups = HashMap::new();
        for target in &self.plan.targets {
            for (item, span) in &modules[&target.id] {
                if let TempGlobalStmt::MacroUnit(group) = item {
                    let name = format!("{}::{}", target.module_name, group.name);
                    if groups
                        .insert(name.clone(), (target.id, group.clone()))
                        .is_some()
                    {
                        return Err(format!(
                            "Duplicate macro unit {name}\n  at {}",
                            self.location(target.id, *span)
                        ));
                    }
                }
            }
        }
        for id in &self.plan.order {
            let module = modules.get_mut(id).unwrap();
            let mut lowered = Vec::with_capacity(module.len());
            for (item, span) in std::mem::take(module) {
                let bindings = match item {
                    TempGlobalStmt::MacroBinding(binding) => vec![(binding, span, *id)],
                    TempGlobalStmt::MacroUnit(_) => continue,
                    TempGlobalStmt::Unit(unit) if !unit.macro_units.is_empty() => {
                        let mut unsafe_marker = false;
                        let mut methods = HashSet::new();
                        let mut bindings = Vec::new();
                        for (path, location) in &unit.macro_units {
                            if path.segments == mlc_core::ast::builtins::UNSAFE_MARKER {
                                if unsafe_marker {
                                    return Err(format!(
                                        "Duplicate std::meta::Unsafe marker\n  at {}",
                                        self.location(*id, *location)
                                    ));
                                }
                                if !self.imports_meta(*id) {
                                    return Err(format!(
                                        "std::meta::Unsafe requires `import std::meta;`\n  at {}",
                                        self.location(*id, *location)
                                    ));
                                }
                                unsafe_marker = true;
                                continue;
                            }
                            if !unit.generics.is_empty() {
                                return Err(format!(
                                    "Macro unit applications require a concrete Unit\n  at {}",
                                    self.location(*id, unit.name_span)
                                ));
                            }
                            let name = self.binding_name(path, *id)?;
                            let Some((owner, group)) =
                                groups.get(&name).filter(|(owner, group)| {
                                    *owner == *id
                                        || (group.visibility == TempVisibility::Export
                                            && self.visible[id].contains(owner))
                                })
                            else {
                                return Err(format!(
                                    "Unknown or inaccessible macro unit {name}\n  at {}",
                                    self.location(*id, *location)
                                ));
                            };
                            for (binding, _) in &group.bindings {
                                if !methods.insert(binding.symbol.name.clone()) {
                                    return Err(format!(
                                        "Duplicate method {} in macro units applied to {}\n  at {}",
                                        binding.symbol.name,
                                        unit.name,
                                        self.location(*id, *location)
                                    ));
                                }
                                let mut binding = binding.clone();
                                binding.receiver_type = Some(ty(&unit.name, unit.name_span));
                                binding.symbol.name_span = *location;
                                bindings.push((binding, *location, *owner));
                            }
                        }
                        lowered.push((TempGlobalStmt::Unit(unit), span));
                        bindings
                    }
                    item => {
                        lowered.push((item, span));
                        continue;
                    }
                };
                for (binding, span, lookup_owner) in bindings {
                    let interface = self
                        .bind(binding, *id, lookup_owner, span, &units)
                        .map_err(|error| format!("{error}\n  at {}", self.location(*id, span)))?;
                    lowered.push((TempGlobalStmt::Interface(interface), span));
                }
            }
            *module = lowered;
        }
        Ok(())
    }

    pub(super) fn location(&self, owner: usize, span: Span) -> String {
        let target = &self.plan.targets[owner];
        if let TargetInput::Source { lines, .. } = &target.input {
            if let Some(position) = lines.span_start(span) {
                return format!(
                    "{}:{}:{}",
                    target.file.display(),
                    position.line,
                    position.column
                );
            }
        }
        format!(
            "{} (bytes {}..{})",
            target.file.display(),
            span.start,
            span.end
        )
    }

    fn bind(
        &mut self,
        binding: TempMacroBinding,
        owner: usize,
        lookup_owner: usize,
        span: Span,
        units: &HashMap<String, TempUnit>,
    ) -> Result<TempInterface, String> {
        let mut symbol = binding.symbol;
        let name = self.binding_name(&binding.macro_name, lookup_owner)?;
        let def = self
            .definitions
            .get(&name)
            .cloned()
            .ok_or_else(|| format!("Unknown type-bound macro {name}!"))?;
        if def.owner != lookup_owner
            && (!self.visible[&lookup_owner].contains(&def.owner)
                || def.value.visibility != TempVisibility::Export)
        {
            return Err(format!("Macro {name}! is not imported or exported"));
        }
        if !self.imports_meta(def.owner) {
            return Err(format!(
                "Macro {name}! requires `import std::meta;` in its defining module"
            ));
        }
        let receiver = def
            .value
            .receiver
            .as_ref()
            .ok_or_else(|| format!("Macro {name}! is not a type-bound macro"))?;
        if !symbol.has_self
            || symbol.mutable != receiver.mutable
            || !symbol.generics.iter().map(TempGenericParam::dump).eq(def
                .value
                .generics
                .iter()
                .map(TempGenericParam::dump))
        {
            return Err(format!(
                "Interface {} must match the receiver and function generics of {name}!",
                symbol.name
            ));
        }
        let receiver_type = binding.receiver_type.ok_or("Missing macro receiver type")?;
        let (base, arguments) = owner_parts(&receiver_type.0)?;
        let unit_name = self.binding_name(base, owner)?;
        let module = self.plan.targets[owner].module_name;
        if !unit_name
            .rsplit_once("::")
            .is_some_and(|(defined_in, _)| defined_in == module)
            || !(units.contains_key(&unit_name) || self.meta_enums.contains_key(&unit_name))
        {
            return Err(format!(
                "Type-bound macro {name}! can only derive for a type defined in the current module, found {unit_name}"
            ));
        }
        if let Some((left, _)) = &symbol.owner {
            if self.binding_name(left, owner)? != unit_name
                || !same_types(&symbol.owner_args, arguments)
            {
                return Err(format!(
                    "Interface owner must match the type argument of {name}!"
                ));
            }
        } else {
            symbol.owner = Some((base.clone(), receiver_type.1));
            symbol.owner_args = arguments.to_vec();
        }
        let unit = units.get(&unit_name);
        if let Some(unit) = unit {
            if arguments.len() != unit.generics.len() {
                return Err(format!(
                    "Macro {name}! requires a concrete instance of {unit_name}"
                ));
            }
        }
        let reflection = Reflection {
            type_parameter: receiver.type_parameter.clone(),
            receiver_type,
            fields: unit
                .filter(|unit| !unit.is_union)
                .map(|unit| unit.members.iter().cloned().map(std::rc::Rc::new).collect()),
            binding_span: span,
            generics: unit.map(|unit| unit.generics.clone()).unwrap_or_default(),
        };
        let mut macro_params = def.value.params;
        let mut macro_return = def.value.return_type;
        for ty in macro_params
            .iter_mut()
            .filter_map(|param| param.ty.as_mut())
            .chain(macro_return.iter_mut())
        {
            reflection.substitute_type(ty);
        }
        let mut pack = def.pack;
        if let Some(pack::Pack::Homogeneous(ty)) = &mut pack {
            reflection.substitute_type(ty);
        }
        let mut expansion = None;
        if let Some(pack) = pack {
            let parameter = macro_params.pop().unwrap();
            let first = macro_params.len();
            let mut arguments = Vec::new();
            for (i, actual) in symbol.params.iter().enumerate().skip(first) {
                let mut expanded = parameter.clone();
                expanded.name = format!("__macro_arg_{i}");
                expanded.ty =
                    match &pack {
                        pack::Pack::Homogeneous(element) => Some(element.clone()),
                        pack::Pack::Args(None) => actual.ty.clone(),
                        pack::Pack::Args(Some(_)) => return Err(
                            "A derived method must declare its constraints on the method generics"
                                .into(),
                        ),
                    };
                macro_params.push(expanded);
                arguments.push(actual.name.clone());
            }
            expansion = Some((
                parameter.name,
                reflection::MacroArgs::Variadic {
                    caller: owner,
                    arguments: arguments.into(),
                    ty: pack.ty(),
                },
            ));
        }
        if macro_params.len() != symbol.params.len()
            || macro_params
                .iter()
                .zip(&symbol.params)
                .any(|(expected, actual)| type_text(&expected.ty) != type_text(&actual.ty))
            || type_text(&macro_return) != type_text(&symbol.return_type)
        {
            return Err(format!(
                "Interface {} must match the parameter and return types of {name}!",
                symbol.name
            ));
        }
        symbol.macro_generated = true;
        if self.signatures_only {
            return Ok(TempInterface { symbol, body: None });
        }
        let mut body = def.value.body;
        if let Some((binding, value)) = def.value.pre {
            body.statements.insert(
                0,
                (
                    TempStmt::Precheck {
                        binding,
                        value,
                        function: false,
                    },
                    span,
                ),
            );
        }
        let parameters = macro_params
            .into_iter()
            .zip(&symbol.params)
            .map(|(expected, actual)| (expected.name, actual.name.clone()))
            .collect();
        substitute_scope(&mut body, &parameters);
        self.calls.push(MacroCallInfo {
            owner,
            span,
            signature: format!(
                "macro<{}> func {}!",
                reflection.type_parameter, def.value.name
            ),
            parameters: vec![],
            definition: (def.owner, def.value.name_span),
        });
        self.pack = expansion;
        self.reflection = Some(reflection);
        let result = self.scope(&mut body, def.owner, &HashMap::new(), 0);
        self.pack = None;
        self.reflection = None;
        result.map_err(|error| {
            format!(
                "{error}\n  in {name}! at {}",
                self.location(def.owner, def.value.name_span)
            )
        })?;
        Ok(TempInterface {
            symbol,
            body: Some(body),
        })
    }

    fn qualified(&self, path: &TempPath, owner: usize) -> String {
        let name = path.segments.join("::");
        if path.segments.len() == 1 {
            format!("{}::{name}", self.plan.targets[owner].module_name)
        } else {
            name
        }
    }

    pub(super) fn binding_name(&self, path: &TempPath, owner: usize) -> Result<String, String> {
        let mut name = self.qualified(path, owner);
        let mut seen = HashSet::new();
        while let Some((target, exported)) = self.aliases.get(&name) {
            let (module, _) = name.rsplit_once("::").unwrap();
            if !exported && module != self.plan.targets[owner].module_name {
                return Err(format!("Private alias {name}"));
            }
            if !seen.insert(name.clone()) {
                return Err(format!("Cyclic alias {name} in macro binding"));
            }
            name = if target.contains("::") {
                target.clone()
            } else {
                format!("{module}::{target}")
            };
        }
        Ok(name)
    }
}

fn owner_parts(ty: &TempType) -> Result<(&TempPath, &[Spanned<TempType>]), String> {
    match ty {
        TempType::Path(path) => Ok((path, &[])),
        TempType::Generic { base, args } => Ok((base, args)),
        _ => Err(format!("Invalid interface owner {}", ty.dump())),
    }
}

fn same_types(left: &[Spanned<TempType>], right: &[Spanned<TempType>]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(left, right)| left.0.dump() == right.0.dump())
}

fn type_text(ty: &Option<Spanned<TempType>>) -> Option<String> {
    ty.as_ref().map(|(ty, _)| ty.dump())
}

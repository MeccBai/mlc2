//! Generate concrete interfaces from type-bound macros.
use super::reflection::Reflection;
use super::*;

impl Expander<'_> {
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
                            (target.id, unit.clone()),
                        )),
                        _ => None,
                    })
            })
            .collect();
        for id in &self.plan.order {
            let module = modules.get_mut(id).unwrap();
            let mut lowered = Vec::with_capacity(module.len());
            let mut groups = HashSet::new();
            for (item, span) in std::mem::take(module) {
                let bindings = match item {
                    TempGlobalStmt::MacroBinding(binding) => vec![(binding, span)],
                    TempGlobalStmt::MacroUnit(unit) => {
                        if !groups.insert(unit.name.clone()) {
                            return Err(format!("Duplicate macro unit {}", unit.name));
                        }
                        unit.bindings
                    }
                    item => {
                        lowered.push((item, span));
                        continue;
                    }
                };
                for (binding, span) in bindings {
                    let interface = self
                        .bind(binding, *id, span, &units)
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
        span: Span,
        units: &HashMap<String, (usize, TempUnit)>,
    ) -> Result<TempInterface, String> {
        let mut symbol = binding.symbol;
        let name = self.binding_name(&binding.macro_name, owner)?;
        let def = self
            .definitions
            .get(&name)
            .cloned()
            .ok_or_else(|| format!("Unknown type-bound macro {name}!"))?;
        if def.owner != owner
            && (!self.visible[&owner].contains(&def.owner)
                || def.value.visibility != TempVisibility::Export)
        {
            return Err(format!("Macro {name}! is not imported or exported"));
        }
        if !self.plan.targets[def.owner].requires.iter().any(|id| {
            matches!(
                self.plan.targets[*id].input,
                TargetInput::Builtin(crate::ast::builtins::BuiltinModule::Meta)
            )
        }) {
            return Err(format!(
                "Macro {name}! requires `import std::meta;` in its defining module"
            ));
        }
        let receiver = def
            .value
            .receiver
            .as_ref()
            .ok_or_else(|| format!("Macro {name}! is not a type-bound macro"))?;
        if !symbol.has_self || symbol.mutable != receiver.mutable || !symbol.generics.is_empty() {
            return Err(format!(
                "Interface {} must use the receiver of {name}! and have a concrete signature",
                symbol.name
            ));
        }
        let (base, arguments) = owner_parts(&binding.receiver_type.0)?;
        let unit_name = self.binding_name(base, owner)?;
        if let Some((left, _)) = &symbol.owner {
            if self.binding_name(left, owner)? != unit_name
                || !same_types(&symbol.owner_args, arguments)
            {
                return Err(format!(
                    "Interface owner must match the type argument of {name}!"
                ));
            }
        } else {
            symbol.owner = Some((base.clone(), binding.receiver_type.1));
            symbol.owner_args = arguments.to_vec();
        }
        let unit = units.get(&unit_name);
        if let Some((unit_owner, unit)) = unit {
            if *unit_owner != owner
                && (!self.visible[&owner].contains(unit_owner)
                    || unit.visibility != TempVisibility::Export)
            {
                return Err(format!("Type {unit_name} is not imported or exported"));
            }
            if arguments.len() != unit.generics.len() {
                return Err(format!(
                    "Macro {name}! requires a concrete instance of {unit_name}"
                ));
            }
        }
        let short_name = unit_name.rsplit("::").next().unwrap_or(&unit_name);
        let type_name = if arguments.is_empty() {
            short_name.to_owned()
        } else {
            format!(
                "{}<{}>",
                short_name,
                arguments
                    .iter()
                    .map(|arg| arg.0.dump())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        let reflection = Reflection {
            type_parameter: receiver.type_parameter.clone(),
            receiver_type: binding.receiver_type,
            type_name,
            fields: unit
                .filter(|(_, unit)| !unit.is_union)
                .map(|(_, unit)| unit.members.iter().cloned().map(std::rc::Rc::new).collect()),
            members: HashMap::new(),
            binding_span: span,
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
        if self.signatures_only {
            return Ok(TempInterface { symbol, body: None });
        }
        let mut body = def.value.body;
        if let Some(value) = def.value.pre {
            body.statements.insert(
                0,
                (
                    TempStmt::Precheck {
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
        self.reflection = Some(reflection);
        let result = self.scope(&mut body, def.owner, &HashMap::new(), 0);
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

    fn binding_name(&self, path: &TempPath, owner: usize) -> Result<String, String> {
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

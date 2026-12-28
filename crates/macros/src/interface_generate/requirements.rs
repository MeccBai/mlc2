//! A macro unit used as a capability supplies signatures only.
use super::*;

pub(super) type Groups = HashMap<String, (usize, TempMacroUnit)>;

impl Expander<'_> {
    pub(super) fn lookup_group<'a>(
        &self,
        groups: &'a Groups,
        path: &TempPath,
        caller: usize,
    ) -> Result<&'a (usize, TempMacroUnit), String> {
        let name = self.binding_name(path, caller)?;
        groups
            .get(&name)
            .filter(|(owner, group)| {
                *owner == caller
                    || (group.visibility == TempVisibility::Export
                        && self.visible[&caller].contains(owner))
            })
            .ok_or_else(|| format!("Unknown or inaccessible macro unit {name}"))
    }

    pub(super) fn lower_requirements(
        &mut self,
        groups: &Groups,
        caller: usize,
        (expr, _): &mut Spanned<CapabilityExpr>,
    ) -> Result<(), String> {
        use CapabilityExpr::*;
        match expr {
            And(a, b) | Or(a, b) => {
                self.lower_requirements(groups, caller, a)?;
                self.lower_requirements(groups, caller, b)
            }
            MacroUnit {
                target,
                unit: (path, site),
            } => {
                let site = *site;
                match self.group_requirements(groups, caller, path, site) {
                    Ok(requirements) => {
                        *expr = Interface {
                            target: target.clone(),
                            parameters: Vec::new(),
                            requirements,
                        };
                        Ok(())
                    }
                    Err(message) => self.issue(
                        caller,
                        site,
                        format!("{message}\n  at {}", self.location(caller, site)),
                    ),
                }
            }
            _ => Ok(()),
        }
    }

    fn group_requirements(
        &self,
        groups: &Groups,
        caller: usize,
        path: &TempPath,
        site: Span,
    ) -> Result<Vec<Spanned<TempConstraints>>, String> {
        let (owner, group) = self.lookup_group(groups, path, caller)?;
        let mut requirements = Vec::new();
        let mut names = HashSet::new();
        for (binding, _) in &group.bindings {
            let method = &binding.symbol;
            if !matches!(
                method.visibility,
                TempVisibility::Public | TempVisibility::Api
            ) {
                continue;
            }
            if !names.insert(&method.name) {
                return Err(format!(
                    "Duplicate method {} in macro unit {}",
                    method.name, group.name
                ));
            }
            let mut symbol = method.clone();
            if *owner != caller {
                Signature {
                    expander: self,
                    owner: *owner,
                    generics: &method.generics,
                    receiver: None,
                }
                .import_method(&mut symbol, site)?;
                symbol.name_span = site;
                symbol.receiver_span = symbol.receiver_span.map(|_| site);
            }
            requirements.push((TempConstraints::Interface(symbol), site));
        }
        if requirements.is_empty() {
            return Err(format!("Macro unit {} has no public methods", group.name));
        }
        Ok(requirements)
    }
}

impl Signature<'_, '_> {
    fn import_method(&self, method: &mut TempInterfaceSymbol, site: Span) -> Result<(), String> {
        for g in &mut method.generics {
            g.name_span = site;
            if let Some((path, span)) = &mut g.constraint {
                *span = site;
                self.import_path(path)?;
            }
            for ty in g.constraint_args.iter_mut().chain(&mut g.const_type) {
                self.import_type(ty, site)?;
            }
        }
        for ty in method
            .params
            .iter_mut()
            .filter_map(|p| p.ty.as_mut())
            .chain(&mut method.return_type)
        {
            self.import_type(ty, site)?;
        }
        Ok(())
    }

    fn import_path(&self, path: &mut TempPath) -> Result<(), String> {
        path.segments = self.name(path)?.split("::").map(str::to_owned).collect();
        Ok(())
    }

    fn import_type(&self, (ty, span): &mut Spanned<TempType>, site: Span) -> Result<(), String> {
        *span = site;
        use TempType::*;
        match ty {
            Path(path) => self.import_path(path)?,
            Generic { base, args } => {
                self.import_path(base)?;
                for arg in args {
                    self.import_type(arg, site)?;
                }
            }
            Reference { inner, .. }
            | Resource { inner }
            | Projection(inner, _)
            | Associated(_, inner)
            | Array { element: inner, .. }
            | MetaArray { element: inner, .. } => self.import_type(inner, site)?,
            Function {
                params, returns, ..
            } => {
                for param in params.iter_mut().chain(returns.as_deref_mut()) {
                    self.import_type(param, site)?;
                }
            }
            ConstArgument(_) | MutableStr | ConstStr | InferredResource => {}
        }
        Ok(())
    }
}

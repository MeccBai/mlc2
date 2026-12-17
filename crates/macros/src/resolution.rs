use super::*;

#[derive(Default)]
pub(super) struct Aliases<'a> {
    entries: HashMap<&'a str, (&'a str, usize, bool)>,
}

impl<'a> Aliases<'a> {
    pub fn register(&mut self, module: &MacroTarget<'a>, alias: &TempUsing) {
        let key = format!("{}::{}", module.module_name, alias.name);
        if let Some((name, terminal)) = module.usings.get_key_value(&key) {
            self.entries.insert(
                name,
                (
                    terminal,
                    module.id,
                    alias.visibility == TempVisibility::Export,
                ),
            );
        }
    }

    /// Only the publishing module can supply a forwarding signature.
    pub fn resolve(
        &self,
        module: &str,
        path: &TempPath,
    ) -> Result<(String, Option<usize>), String> {
        let name = match path.segments.as_slice() {
            [name] => format!("{module}::{name}"),
            parts => parts.join("::"),
        };
        let Some(&(terminal, publisher, exported)) = self.entries.get(name.as_str()) else {
            return Ok((name, None));
        };
        let foreign = name.rsplit_once("::").unwrap().0 != module;
        if foreign && !exported {
            return Err(format!("Private alias {name}"));
        }
        Ok((terminal.to_owned(), foreign.then_some(publisher)))
    }
}

/// Follow only syntax-level bindings. Casts are transparent for array lengths
/// but must survive argument substitution and string detection.
pub(super) fn immediate<'a>(
    mut value: &'a Spanned<TempExpr>,
    constants: &'a HashMap<String, Spanned<TempExpr>>,
    length: bool,
) -> Result<&'a Spanned<TempExpr>, String> {
    let mut seen = HashSet::new();
    loop {
        match &value.0 {
            TempExpr::Group(inner) => value = inner,
            TempExpr::Path(path) if path.segments.len() == 1 => {
                let name = &path.segments[0];
                let Some(bound) = constants.get(name) else {
                    return Ok(value);
                };
                if !seen.insert(name) {
                    return Err(format!("Cyclic macro constant {name}"));
                }
                value = bound;
            }
            TempExpr::Call {
                callee: TempCallee::GenericPath { path, args: types },
                args,
            } if length
                && path.segments == ["cast"]
                && args.len() == 1
                && matches!(types.as_slice(), [(TempType::Path(path), _)] if path.segments == ["u64"]) =>
            {
                value = &args[0];
            }
            _ => return Ok(value),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_chains_resolve_and_cycles_stop() {
        let span = (0..0).into();
        let mut constants: HashMap<_, _> = (0..100)
            .map(|i| (format!("x{i}"), expr(&format!("x{}", i + 1), span)))
            .collect();
        let start = expr("x0", span);
        constants.insert("x100".into(), (args_count(5, span), span));
        assert!(matches!(
            immediate(&start, &constants, false).unwrap().0,
            TempExpr::Call { .. }
        ));
        assert!(matches!(
            immediate(&start, &constants, true).unwrap().0,
            TempExpr::Literal { .. }
        ));
        constants.insert("x100".into(), expr("x4", span));
        assert!(immediate(&start, &constants, true).is_err());
    }

    #[test]
    fn alias_visibility_and_forwarding_follow_publisher() {
        let mut aliases = Aliases::default();
        aliases.entries.insert("a::b::F", ("other::F", 3, false));
        let path = path("a::b::F");
        assert!(aliases.resolve("a", &path).is_err());
        assert_eq!(
            aliases.resolve("a::b", &path).unwrap(),
            ("other::F".into(), None)
        );
        aliases.entries.insert("a::b::F", ("other::F", 3, true));
        assert_eq!(
            aliases.resolve("a", &path).unwrap(),
            ("other::F".into(), Some(3))
        );
    }
}

use mlc_syntax::parser::out::*;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct Symbols {
    #[serde(flatten)]
    pub summary: super::InterfaceSummary,
    pub units: Vec<TempUnit>,
    pub enums: Vec<TempEnum>,
    pub functions: Vec<TempFuncSymbol>,
    pub interfaces: Vec<TempInterfaceSymbol>,
    pub generics: Vec<TempGeneric>,
    pub inner: TempModule,
}

impl Symbols {
    pub fn from_module(module: &TempModule) -> Self {
        let mut symbols = Self::default();
        for (item, span) in module {
            match item {
                TempGlobalStmt::Unit(v) if exported(v.visibility) => symbols.units.push(v.clone()),
                TempGlobalStmt::Enum(v) if exported(v.visibility) => symbols.enums.push(v.clone()),
                TempGlobalStmt::Func(v) if exported(v.symbol.visibility) => {
                    symbols.functions.push(v.symbol.clone())
                }
                TempGlobalStmt::Interface(v) if exported(v.symbol.visibility) => {
                    symbols.interfaces.push(v.symbol.clone())
                }
                TempGlobalStmt::Generic(v) if exported(v.visibility) => {
                    symbols.generics.push(v.clone())
                }
                TempGlobalStmt::Import(_) => {}
                item => {
                    let item = match item {
                        TempGlobalStmt::Func(v) => TempGlobalStmt::Func(TempFunc {
                            symbol: v.symbol.clone(),
                            body: None,
                        }),
                        TempGlobalStmt::Interface(v) => TempGlobalStmt::Interface(TempInterface {
                            symbol: v.symbol.clone(),
                            body: None,
                        }),
                        TempGlobalStmt::MacroFunc(v) => TempGlobalStmt::MacroFunc(TempMacroFunc {
                            attributes: v.attributes.clone(),
                            receiver: v.receiver.clone(),
                            visibility: v.visibility,
                            name: v.name.clone(),
                            name_span: v.name_span,
                            generics: v.generics.clone(),
                            params: v.params.clone(),
                            return_type: v.return_type.clone(),
                            pre: None,
                            body: TempScope {
                                origin: None,
                                statements: vec![],
                            },
                        }),
                        _ => item.clone(),
                    };
                    symbols.inner.push((item, *span));
                }
            }
        }
        symbols.units.sort_by(|a, b| a.name.cmp(&b.name));
        symbols.enums.sort_by(|a, b| a.name.cmp(&b.name));
        symbols.functions.sort_by(|a, b| a.name.cmp(&b.name));
        symbols.interfaces.sort_by(|a, b| a.name.cmp(&b.name));
        symbols.generics.sort_by(|a, b| a.name.cmp(&b.name));
        symbols
    }

    /// Hash public signatures plus alias/type dependencies. Ignore private function bodies.
    pub fn public_hash(&self) -> Result<String, String> {
        Ok(self.public_surface()?.0)
    }

    pub(super) fn public_surface(&self) -> Result<(String, bool), String> {
        let mut value = self.clone();
        value.summary.ctfe_eligibility.clear();
        let aliases = super::using::public_table(self);
        value.summary.using_table = aliases.table;
        value.inner.retain_mut(|(item, _)| {
            match item {
                TempGlobalStmt::Using(alias) => {
                    if alias.visibility != TempVisibility::Export {
                        return false;
                    }
                    if let Some(target) = value.summary.using_table.get(&alias.name) {
                        alias.target.0 = TempType::Path(TempPath {
                            segments: target.split("::").map(str::to_owned).collect(),
                        });
                    }
                    true
                }
                // An exported alias can publish a private callable independently of its name.
                TempGlobalStmt::Func(f) => aliases.local_targets.contains(&f.symbol.name),
                // Core derives overload visibility from the resolved owner.
                TempGlobalStmt::Interface(interface) => interface
                    .symbol
                    .attributes
                    .iter()
                    .any(|attribute| attribute.starts_with("operator(")),
                TempGlobalStmt::MacroFunc(_)
                | TempGlobalStmt::MacroBinding(_)
                | TempGlobalStmt::MacroUnit(_)
                | TempGlobalStmt::Unit(_)
                | TempGlobalStmt::Enum(_)
                | TempGlobalStmt::Generic(_) => true,
                _ => false,
            }
        });
        // Sorting the canonical encoded declarations avoids source-order noise.
        let mut keyed = value
            .inner
            .into_iter()
            .map(|item| Ok((super::semantic_hash(&item)?, item)))
            .collect::<Result<Vec<_>, String>>()?;
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        value.inner = keyed.into_iter().map(|(_, item)| item).collect();
        // A qualified path in an unresolved signature can carry an imported layout
        // (including via aliases). Keep the dependency closure in that case.
        // Summary keys are user symbols. A name such as read_span must not
        // be stripped as syntax metadata or interpreted as a module path.
        let summary = std::mem::take(&mut value.summary);
        let mut encoded = serde_json::to_value(&value).map_err(|e| e.to_string())?;
        let external = super::using::has_external_path(&value)
            || summary
                .using_table
                .values()
                .any(|target| target.contains("::"));
        super::hashes::strip_positions(&mut encoded);
        let serde_json::Value::Object(facts) =
            serde_json::to_value(summary).map_err(|e| e.to_string())?
        else {
            unreachable!("InterfaceSummary serializes as a field map")
        };
        encoded.as_object_mut().unwrap().extend(facts);
        Ok((super::hashes::canonical_hash(&encoded)?, external))
    }

    pub fn declarations(&self) -> TempModule {
        let span = (0..0).into();
        let mut module = self.inner.clone();
        module.extend(
            self.units
                .iter()
                .cloned()
                .map(|v| (TempGlobalStmt::Unit(v), span)),
        );
        module.extend(
            self.enums
                .iter()
                .cloned()
                .map(|v| (TempGlobalStmt::Enum(v), span)),
        );
        module.extend(
            self.functions
                .iter()
                .cloned()
                .map(|symbol| (TempGlobalStmt::Func(TempFunc { symbol, body: None }), span)),
        );
        module.extend(self.interfaces.iter().cloned().map(|symbol| {
            (
                TempGlobalStmt::Interface(TempInterface { symbol, body: None }),
                span,
            )
        }));
        module.extend(
            self.generics
                .iter()
                .cloned()
                .map(|v| (TempGlobalStmt::Generic(v), span)),
        );
        module
    }
}

fn exported(visibility: TempVisibility) -> bool {
    matches!(visibility, TempVisibility::Export | TempVisibility::Api)
}

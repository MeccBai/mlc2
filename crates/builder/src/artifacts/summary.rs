//! Resolved facts that are part of the public contract but absent from syntax.
use super::{GlobalSignatures, Purity, semantic_hash};
use mlc_semantic::ast::ops::*;
use mlc_semantic::ast::{config::FileId, linear::ConstantData, symbols::PackageSymbolTable};
use serde::{Deserialize, Serialize};

/// Flattened into Symbols to retain the existing artifact keys and hash inputs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase", default)]
pub struct InterfaceSummary {
    pub using_table: mlc_semantic::ast::symbols::UsingTable,
    pub purity: Purity,
    pub ctfe_eligibility: std::collections::BTreeMap<String, bool>,
    pub global_signatures: GlobalSignatures,
}

impl InterfaceSummary {
    pub fn extract(package: &PackageSymbolTable, file: FileId) -> Result<Self, String> {
        fn encode(data: &ConstantData) -> serde_json::Value {
            match data {
                ConstantData::Scalar(v) => serde_json::json!(["scalar", v.value]),
                ConstantData::String(s) => serde_json::json!(["str", s]),
                ConstantData::StringPointer(s) => serde_json::json!(["str_ptr", s]),
                ConstantData::Array { values, .. } | ConstantData::Unit { values, .. } => {
                    serde_json::Value::Array(values.iter().map(encode).collect())
                }
            }
        }
        let table = package.file(file).unwrap();
        let mut signatures = GlobalSignatures::new();
        for (name, value) in &table.tables {
            if value.exported {
                let members: Vec<_> = value
                    .rows
                    .iter()
                    .map(|row| row.concrete.format(package))
                    .collect();
                let hash = semantic_hash(&(&value.policy, members))?;
                signatures.insert(name.clone(), (value.contract.name.clone(), Some(hash)));
            }
        }
        for name in &table.exported_globals {
            let binding = &table.globals[name].1;
            let value = binding
                .constant_value()
                .map(|v| semantic_hash(&encode(v)))
                .transpose()?;
            signatures.insert(name.clone(), (binding.var_type.format(package), value));
        }
        Ok(Self {
            using_table: table.usings.clone(),
            purity: table.purity.clone(),
            ctfe_eligibility: table.ctfe_eligibility.clone(),
            global_signatures: signatures,
        })
    }

    // Exported constants are materialized by global analysis. Their signatures
    // record fingerprints for invalidation, not the values to install.
    pub fn install(&self, package: &mut PackageSymbolTable, file: FileId) {
        package
            .file_mut(file)
            .unwrap()
            .ctfe_eligibility
            .clone_from(&self.ctfe_eligibility);
        package
            .file_mut(file)
            .unwrap()
            .purity
            .clone_from(&self.purity);
    }
}

#[cfg(test)]
mod tests {
    use crate::artifacts::{Symbols, from_binary, to_binary};

    #[test]
    fn symbol_names_are_not_source_positions() {
        let mut symbols = Symbols::default();
        symbols.summary.purity.insert("read_span".into(), true);
        let before = symbols.public_hash().unwrap();
        symbols.summary.purity.insert("read_span".into(), false);
        assert_ne!(before, symbols.public_hash().unwrap());
        symbols.summary.purity.clear();
        for name in ["start", "end", "context"] {
            symbols.summary.purity.insert(name.into(), true);
        }
        let before = symbols.public_hash().unwrap();
        symbols.summary.purity.insert("context".into(), false);
        assert_ne!(before, symbols.public_hash().unwrap());
    }

    #[test]
    fn resolved_facts_roundtrip_and_contribute_to_public_hash() {
        let mut symbols = Symbols::default();
        let empty = symbols.public_hash().unwrap();
        symbols.summary.purity.insert("read".into(), false);
        let purity = symbols.public_hash().unwrap();
        assert_ne!(empty, purity);
        symbols
            .summary
            .global_signatures
            .insert("n".into(), ("i32".into(), Some("value".into())));
        assert_ne!(purity, symbols.public_hash().unwrap());
        assert_eq!(
            symbols.public_hash().unwrap(),
            crate::artifacts::semantic_hash(&symbols).unwrap()
        );
        let value = serde_json::to_value(&symbols).unwrap();
        assert_eq!(value["Purity"]["read"], false);
        assert_eq!(value["GlobalSignatures"]["n"][0], "i32");
        let public = symbols.public_hash().unwrap();
        symbols
            .summary
            .ctfe_eligibility
            .insert("private".into(), true);
        assert_eq!(symbols.public_hash().unwrap(), public);
        let bytes = to_binary(&symbols).unwrap();
        assert_eq!(from_binary::<Symbols>(&bytes).unwrap(), symbols);
    }
}

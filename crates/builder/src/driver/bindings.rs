//! Driver names are resolved only against imported Driver contracts. Until
//! package binding lands, never discard an inject or custom attribute silently.
use mlc_diagnostic::Diagnostic;
use mlc_syntax::parser::out::{
    TempConstraints, TempGlobalStmt as Item, TempInjectArg, TempInterfaceSymbol, TempModule,
    TempParam,
};
use std::{ops::Range, path::Path};

pub(super) fn validate(
    module: &TempModule,
    item: &Item,
    file: &Path,
    text: &str,
    span: Range<usize>,
    errors: &mut Vec<Diagnostic>,
) {
    if let Item::Inject(call) = item {
        for (arg, at) in &call.args {
            let TempInjectArg::CodeOf(path) = arg else {
                continue;
            };
            if let [name] = path.segments.as_slice()
                && macro_only(module, name)
            {
                errors.push(
                    Diagnostic::error(format!("Cannot reflect macro {name}")).at(
                        file.to_string_lossy(),
                        text,
                        at.start..at.end,
                    ),
                );
                return;
            }
        }
    }
    let mut report = |msg: String| {
        errors.push(Diagnostic::error(msg).at(file.to_string_lossy(), text, span.clone()))
    };
    if let Item::Inject(call) = item {
        report(format!(
            "Cannot execute inject {}::{}# without a bound Driver target",
            call.target, call.entry
        ));
        return;
    }
    visit_attributes(item, |attrs| {
        for attr in attrs {
            let name = attr.split('(').next().unwrap();
            if name.contains("::") {
                report(format!("Unknown Driver attribute {name}"));
            }
        }
    });
}

// A macro and an ordinary declaration can share a spelling. A bare name
// selects the ordinary declaration even if it follows the inject.
fn macro_only(module: &TempModule, name: &str) -> bool {
    let mut found = false;
    for (item, _) in module {
        let (candidate, is_macro) = match item {
            Item::MacroFunc(f) => (&f.name, true),
            Item::MacroBinding(b) => (&b.symbol.name, true),
            Item::MacroUnit(u) => (&u.name, true),
            Item::Func(f) => (&f.symbol.name, false),
            Item::Interface(i) => (&i.symbol.name, false),
            Item::Unit(u) => (&u.name, false),
            Item::Enum(e) => (&e.name, false),
            Item::Using(u) => (&u.name, false),
            Item::Generic(g) => (&g.name, false),
            Item::Variable(v) => (&v.name, false),
            _ => continue,
        };
        if candidate == name {
            if !is_macro {
                return false;
            }
            found = true;
        }
    }
    found
}

pub fn visit_attributes(item: &Item, mut visit: impl FnMut(&[String])) {
    fn params(list: &[TempParam], visit: &mut impl FnMut(&[String])) {
        for p in list {
            visit(&p.attributes);
        }
    }
    fn method(symbol: &TempInterfaceSymbol, visit: &mut impl FnMut(&[String])) {
        visit(&symbol.attributes);
        params(&symbol.params, visit);
    }
    match item {
        Item::Func(f) | Item::Driver(f) => {
            visit(&f.symbol.attributes);
            params(&f.symbol.params, &mut visit);
        }
        Item::Interface(i) => method(&i.symbol, &mut visit),
        Item::MacroBinding(b) => method(&b.symbol, &mut visit),
        Item::MacroFunc(f) => {
            visit(&f.attributes);
            params(&f.params, &mut visit);
        }
        Item::MacroUnit(u) => {
            visit(&u.attributes);
            for (b, _) in &u.bindings {
                method(&b.symbol, &mut visit);
            }
        }
        Item::Unit(u) => {
            visit(&u.attributes);
            for member in &u.members {
                visit(&member.attributes);
            }
        }
        Item::Generic(g) => {
            visit(&g.attributes);
            g.visit_interfaces(|_, _, requirements| {
                for (req, _) in requirements {
                    if let TempConstraints::Interface(i) = req {
                        method(i, &mut visit);
                    }
                }
            });
        }
        Item::Enum(e) => {
            visit(&e.attributes);
            for attrs in &e.variant_attributes {
                visit(attrs);
            }
        }
        Item::Variable(v) => visit(&v.attributes),
        Item::Using(u) => visit(&u.attributes),
        Item::Import(_) | Item::DriverAttribute(_) | Item::Inject(_) => {}
    }
}

#[test]
fn unbound_driver_syntax_cannot_disappear_from_a_binary() {
    use crate::plan::{BuildPlan, ImportResolver};
    use crate::project::TargetKind;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("main.mml");
    for (source, message) in [
        (
            "inject logos::generate#(std::meta::code_of(trace)); macro func trace!() {}",
            "Cannot reflect macro trace",
        ),
        (
            "inject logos::generate#(std::meta::code_of(Token));",
            "Cannot execute inject logos::generate#",
        ),
        (
            r#"enum Token(i32) { #[logos::token("a")]# Word(0) };"#,
            "Unknown Driver attribute logos::token",
        ),
        (
            "#[logos::lexer]# func main() {}",
            "Unknown Driver attribute logos::lexer",
        ),
    ] {
        std::fs::write(&path, source).unwrap();
        let plan = BuildPlan::discover(&path, &ImportResolver { lib_dirs: vec![] }).unwrap();
        let error = super::validate_target(&plan, TargetKind::Bin).unwrap_err();
        assert!(error.contains(message), "{error:?}");
    }
}

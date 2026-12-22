use super::*;

fn rename(expr: &mut TempExpr, names: &HashMap<String, String>) {
    match expr {
        TempExpr::Path(p) if p.segments.len() == 1 => {
            if let Some(name) = names.get(&p.segments[0]) {
                p.segments[0] = name.clone();
            }
        }
        _ => {}
    }
}

pub(super) use mlc_syntax::parser::out::rewrite::{rewrite_expr, rewrite_scope};
pub(super) fn substitute_scope(scope: &mut TempScope, names: &HashMap<String, String>) {
    rewrite_scope(scope, &|expr| rename(expr, names));
}

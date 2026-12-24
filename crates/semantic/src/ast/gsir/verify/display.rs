//! Interned type names encode arena identity. Render symbolic arguments from
//! their declarations without changing those keys or the concrete formatter.
use super::*;

impl Context<'_> {
    pub(super) fn diagnostic_type(&self, ty: TypeIndex) -> String {
        if ty.is_empty() {
            return "void".into();
        }
        let render = |t| self.diagnostic_type(t);
        let arguments = |types: &[TypeIndex]| types.iter().copied().map(render).collect::<Vec<_>>();
        match self.s.get_type(ty) {
            CompileType::Generic(id) => {
                let param = self.s.get_generic(*id);
                if let Some(projection) = &param.projection {
                    if let Some((owner, name)) = projection.associated_owner() {
                        return SymbolName::member(&render(owner), name);
                    }
                    let query = if projection.args {
                        "args_of"
                    } else {
                        "return_of"
                    };
                    return SymbolName::generic_instance(
                        &format!("std::meta::{query}"),
                        &arguments(&projection.types),
                    );
                }
                if param.name.is_empty() {
                    return param.bound.as_ref().map_or_else(
                        || "_".into(),
                        |bound| constraints::definition(bound.id, self.s).name.clone(),
                    );
                }
                // Generic parameter keys are qualified by their declaring item.
                param.name.rsplit("::").next().unwrap().to_owned()
            }
            CompileType::Unit(unit) if let Some(app) = &unit.application => {
                let mut args = arguments(&app.arguments);
                args.extend(app.const_keys.iter().cloned());
                SymbolName::generic_instance(&app.template_name, &args)
            }
            CompileType::TypePack(items) => {
                SymbolName::generic_instance("std::meta::Types", &arguments(items))
            }
            CompileType::Ref(r) => r.format_base(&render(r.base)),
            CompileType::Function(f) => f.format_with(render),
            CompileType::List(l) => SymbolName::array(&render(l.element_type), l.length),
            CompileType::Qualified { base, immut } if *immut => format!("val {}", render(*base)),
            CompileType::Qualified { base, .. }
                if !matches!(self.s.get_type(*base), CompileType::Str) =>
            {
                render(*base)
            }
            _ => ty.format(self.s),
        }
    }
}

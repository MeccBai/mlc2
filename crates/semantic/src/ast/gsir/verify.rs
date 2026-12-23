//! Definition-time analysis. Unknown means specialization-dependent.
use super::*;
use crate::ast::symbols::SymbolLookup;
use crate::ast::{capability::Summary, constraints, types::CompileType};
use crate::parser::out::*;
use mlc_gsir::verify::{Calls, Host, Projection, Shape, TypeSystem};
use mlc_gsir::verify::{Properties, Property, Template};
use mlc_syntax::operators::Operator;
mod calls;
mod expression;
mod flow;
mod methods;
type Ty = Option<TypeIndex>;
struct Context<'a> {
    c: &'a mut Config,
    s: &'a mut dyn Resolution,

    types: HashMap<String, TypeIndex>,
    owner_bounds: HashMap<GenericIndex, constraints::Bound>,
    combined: HashMap<GenericIndex, Summary>,
}

use crate::ast::{
    function::TemplateBody, symbol_name::SymbolName, symbols::EnumBool, types::base_type::DataType,
};

pub(in crate::ast) fn definitions(
    c: &mut Config,
    s: &mut dyn Resolution,
    pending: &crate::ast::module::PendingBodies,
) {
    for (id, _) in &pending.functions {
        let EnumBool::False(id) = id else { continue };
        let Some(template) = s.current_symbols().function_template(id).cloned() else {
            continue;
        };
        let f = s.get_function(*id, true);
        let signature = Definition {
            types: type_slots(s, &f.generic_map),
            constants: f.const_generics.clone(),
            owner: None,
            receiver: None,
            params: f.params.clone(),
            deferred: f.const_signature.clone(),
            returns: f.ret_type,
            span: f.span,
        };
        signature.check(c, s, &template);
    }
    for (id, _) in &pending.interfaces {
        let EnumBool::False(id) = id else { continue };
        let Some(template) = s.current_symbols().interface_template(id).cloned() else {
            continue;
        };
        let f = s.get_interface(*id, true);
        let signature = Definition {
            types: type_slots(s, &f.generic_map),
            constants: f.const_generics.clone(),
            owner: Some(f.owner),
            receiver: f.receiver_type,
            params: f.params.clone(),
            deferred: None,
            returns: f.ret_type,
            span: f.span,
        };
        signature.check(c, s, &template);
    }
}

fn type_slots(
    s: &dyn SymbolLookup,
    map: &HashMap<String, GenericIndex>,
) -> HashMap<String, TypeIndex> {
    map.iter()
        .filter_map(|(name, id)| {
            s.local_type(&SymbolName::generic_type(*id))
                .map(|t| (name.clone(), t))
        })
        .collect()
}

// Snapshot only the signature. The shared template remains frozen while
// resolving projections may intern symbolic types in the worker's arena.
struct Definition {
    types: HashMap<String, TypeIndex>,
    constants: Vec<crate::ast::const_generic::ConstParam>,
    owner: Ty,
    receiver: Ty,
    params: Vec<(TypeIndex, String)>,
    deferred: Option<(Vec<TempParam>, Option<Spanned<TempType>>)>,
    returns: Ty,
    span: Span,
}

impl Definition {
    fn check(self, c: &mut Config, s: &mut dyn Resolution, template: &TemplateBody) {
        let TemplateBody::Gsir(body) = template else {
            return;
        };
        let Self {
            types,
            constants,
            owner,
            receiver,
            params,
            deferred,
            returns,
            span,
        } = self;
        let mut v = Context {
            c,
            s,

            types,
            owner_bounds: Default::default(),
            combined: Default::default(),
        };
        if let Some(t) = owner {
            v.inherit(t, span);
        }
        mlc_gsir::verify::Definition {
            receiver,
            params: &params,
            deferred,
            returns,
            span,
        }
        .check(
            &mut v,
            body,
            constants.into_iter().map(|p| (p.name, p.ty.0)),
        );
    }
}

impl Context<'_> {
    // Remap by argument position. A method can rename its owner's parameters.
    fn inherit(&mut self, owner: TypeIndex, span: Span) {
        let Some(map) = self.application_bindings(owner) else { return };
        for (&source, &t) in &map {
            let Some(id) = self.generic(t) else { continue };
            let Some(mut inherited) = self.s.get_generic(source).bound.clone() else {
                continue;
            };
            for arg in &mut inherited.args {
                let Some(mapped) =
                    super::substitute(self.c, *arg, &map, self.s, &Default::default(), span)
                else {
                    return;
                };
                *arg = mapped;
            }
            if let Some(existing) = self.summary(t)
                && let Some(extra) = constraints::declaration(inherited.id, self.s)
                    .summary
                    .as_ref()
            {
                match existing.conjunction(extra) {
                    Ok(summary) => {
                        self.combined.insert(id, summary);
                    }
                    Err(reason) => self.error(span, reason),
                }
            }
            self.owner_bounds.insert(id, inherited);
        }
    }
    fn invocation_bound(
        &self,
        t: TypeIndex,
        name: &str,
        op: Option<&Operator>,
    ) -> Option<&constraints::Bound> {
        let id = self.generic(t)?;
        let local = self.s.get_generic(id).bound.as_ref();
        if let Some(bound) = local
            && constraints::declaration(bound.id, self.s)
                .summary
                .as_ref()?
                .invocation(name, op)
                .is_some()
        {
            return local;
        }
        self.owner_bounds.get(&id).or(local)
    }
    // A pending application has no materialized fields. Its arguments are
    // indexed by the declaration's parameters, independent of local spelling.
    fn application_bindings(&self, t: TypeIndex) -> Option<HashMap<GenericIndex,TypeIndex>> {
        if t.is_empty() { return None; }
        let CompileType::Unit(unit) = self.s.get_type(t).unqualified(self.s) else { return None };
        let app = unit.application.as_ref()?;
        let def = self.s.get_generic_unit(app.template);
        Some(def.generics.iter().zip(&app.arguments)
            .map(|(name, &t)| (def.generic_map[name], t)).collect())
    }
    fn generic(&self, t: TypeIndex) -> Option<GenericIndex> {
        if t.is_empty() {
            return None;
        }
        match self.s.get_type(t).unqualified(self.s) {
            CompileType::Generic(id) => Some(*id),
            _ => None,
        }
    }
    fn summary(&self, t: TypeIndex) -> Option<&Summary> {
        if let Some(summary) = self.projected_summary(t) {
            return Some(summary);
        }
        let id = self.generic(t)?;
        if let Some(summary) = self.combined.get(&id) {
            return Some(summary);
        }
        let bound = self
            .s
            .get_generic(id)
            .bound
            .as_ref()
            .or_else(|| self.owner_bounds.get(&id))?;
        constraints::declaration(bound.id, self.s)
            .summary
            .as_deref()
    }
    fn error(&mut self, span: Span, msg: impl Into<String>) {
        constraints::error(self.c, span, msg);
    }
}

impl TypeSystem for Context<'_> {
    type Type = TypeIndex;
    type Id = GenericIndex;
    fn empty(&self, t: TypeIndex) -> bool {
        t.is_empty()
    }
    fn unqualified(&self, t: TypeIndex) -> TypeIndex {
        t.unqualified_index(self.s)
    }
    fn summary(&self, t: TypeIndex) -> Option<&Summary> {
        self.summary(t)
    }
    fn shape(&self, t: TypeIndex) -> Shape<'_, TypeIndex, GenericIndex> {
        if t.is_empty() {
            return Shape::Other;
        }
        match self.s.get_type(t).unqualified(self.s) {
            CompileType::Base(base) => Shape::Base(base),
            CompileType::Generic(id) => {
                let parameter = self.s.get_generic(*id);
                let projection = parameter.projection.as_ref().map(|p| {
                    if let Some((owner, name)) = p.associated_owner() {
                        Projection::Associated(owner, name)
                    } else if let Some(owner) = p.callable_owner() {
                        Projection::Callable(owner)
                    } else {
                        Projection::Other
                    }
                });
                Shape::Generic {
                    id: *id,
                    projection,
                    pack: parameter.type_pack,
                    arguments: parameter.bound.as_ref().map_or(&[], |b| b.args.as_slice()),
                }
            }
            CompileType::Ref(r) => Shape::Reference {
                base: r.base,
                mutable: r.mut_base,
                owned: r.ownership,
            },
            CompileType::TypePack(ts) => Shape::Pack(ts),
            CompileType::List(l) => Shape::List(l.element_type),
            CompileType::Unit(u) => u
                .application
                .as_ref()
                .map_or(Shape::Other, |a| Shape::Application(&a.arguments)),
            _ => Shape::Other,
        }
    }
    fn make_ref(&mut self, t: TypeIndex, mutable: bool) -> TypeIndex {
        t.make_ref(self.s, mutable)
    }
    fn is_ref(&self, t: TypeIndex) -> bool {
        t.is_ref(self.s)
    }
    fn deref(&mut self, t: TypeIndex) -> Ty {
        t.deref(self.s)
    }
    fn type_parameter(&self, name: &str) -> Ty {
        self.types.get(name).copied()
    }
    fn named_type(&self, name: &str) -> Ty {
        self.s.named_type(self.c, name)
    }
    fn application(&mut self, base: &TempPath, args: &[Spanned<TempType>]) -> Ty {
        let index = crate::ast::symbols::resolver::generic_unit(self.c, &base.segments.join("::"), self.s)?;
        let unit = self.s.get_generic_unit(index);
        // Constant arguments and unresolved spreads need the specialization context.
        if !unit.const_generics.is_empty() || args.is_empty() { return None; }
        let span = args[0].1;
        let raw = TempType::Generic { base:base.clone(), args:args.to_vec() };
        crate::ast::types::resolve_type_with_bindings(self.c, (raw,span), self.s, &self.types)
    }
    fn bool_type(&self) -> TypeIndex {
        self.s.get_base(DataType::Boolean, 8, false)
    }
    fn display(&self, t: TypeIndex) -> String {
        self.types
            .iter()
            .find(|(_, v)| **v == t)
            .map(|(n, _)| n.clone())
            .unwrap_or_else(|| t.format(self.s))
    }
    fn diagnostic(&mut self, span: Span, message: String) {
        self.error(span, message)
    }
}

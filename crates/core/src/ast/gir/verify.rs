//! Definition-time analysis. Unknown means specialization-dependent.
use super::*;
use crate::ast::{capability::Summary, constraints, types::CompileType};
use crate::parser::out::*;
use mlc_syntax::operators::Operator;
use std::collections::HashSet;
mod calls;
mod expression;
mod flow;
mod methods;
type Ty = Option<TypeIndex>;
#[derive(Default)]
struct State {
    locals: HashMap<String, Ty>,
}
struct Verifier<'a> {
    c: &'a mut Config,
    s: &'a mut dyn Resolution,
    state: State,
    params: &'a [String],
    types: HashMap<String, TypeIndex>,
    returns: Ty,
    owner_bounds: HashMap<GenericIndex, constraints::Bound>,
    combined: HashMap<GenericIndex, Summary>,
    flow: flow::Flow,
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
        let Some(template) = s.local().function_templates.get(id).cloned() else {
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
        let Some(template) = s.local().interface_templates.get(id).cloned() else {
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
    s: &dyn Resolution,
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
        let TemplateBody::Gir(body) = template else {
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
        let mut v = Verifier {
            c,
            s,
            state: State::default(),
            params: body.parameters(),
            types,
            returns,
            owner_bounds: Default::default(),
            combined: Default::default(),
            flow: Default::default(),
        };
        if let Some(t) = owner {
            v.inherit(t, span);
        }
        if let Some(t) = receiver {
            v.declare("self", Some(t));
        }
        for (t, name) in &params {
            v.declare(name, (!t.is_empty()).then_some(*t));
        }
        if let Some((raw, result)) = deferred {
            for p in raw {
                let t = p.ty.as_ref().and_then(|(ty, _)| v.resolve(ty));
                v.declare(&p.name, t);
            }
            v.returns = result.as_ref().and_then(|(ty, _)| v.resolve(ty));
        }
        for p in constants {
            let ty = v.resolve(&p.ty.0);
            v.declare(&p.name, ty);
        }
        let mut seen = HashSet::new();
        for t in params.iter().map(|p| p.0).chain(returns) {
            v.check_projection(t, span, &mut seen);
        }
        let _ = body.interpret(&mut v);
        v.finish_flow();
    }
}

impl Verifier<'_> {
    // Remap by argument position. A method can rename its owner's parameters.
    fn inherit(&mut self, owner: TypeIndex, span: Span) {
        if owner.is_empty() {
            return;
        }
        let CompileType::Unit(unit) = self.s.get_type(owner).unqualified(self.s) else {
            return;
        };
        let Some(app) = &unit.application else { return };
        let def = self.s.get_generic_unit(app.template);
        let map = def
            .generics
            .iter()
            .zip(&app.arguments)
            .map(|(name, &t)| (def.generic_map[name], t))
            .collect::<HashMap<_, _>>();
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
    fn resolve(&mut self, t: &TempType) -> Ty {
        match t {
            TempType::Associated(_, inner) => self.resolve(&inner.0),
            TempType::Reference { inner, mutable } => {
                Some(self.resolve(&inner.0)?.make_ref(self.s, *mutable))
            }
            TempType::Path(p) => {
                let name = p.segments.join("::");
                self.types
                    .get(&name)
                    .copied()
                    .or_else(|| self.s.named_type(self.c, &name))
            }
            _ => None,
        }
    }
    fn check_projection(&mut self, t: TypeIndex, span: Span, seen: &mut HashSet<TypeIndex>) {
        if t.is_empty() || !seen.insert(t) {
            return;
        }
        match self.s.get_type(t).unqualified(self.s) {
            CompileType::Generic(id) => {
                let Some(projection) = self.s.get_generic(*id).projection.clone() else {
                    return;
                };
                if let Some((owner, name)) = projection.associated_owner()
                    && let Some(id) = self.generic(owner)
                    && !self.s.get_generic(id).type_pack
                    && !self.summary(owner).is_some_and(|s| s.associated(name))
                {
                    self.error(
                        span,
                        format!("Missing associated type requirement `using {name}`"),
                    );
                }
                if let Some(owner) = projection.callable_owner()
                    && let Some(id) = self.generic(owner)
                    && !self.s.get_generic(id).type_pack
                    && !self.summary(owner).is_some_and(|s| {
                        [Operator::Call, Operator::CallMut, Operator::CallOnce]
                            .iter()
                            .any(|op| s.operator(op))
                    })
                {
                    self.error(
                        span,
                        "A callable projection requires a declared Call signature",
                    );
                }
            }
            CompileType::Ref(r) => self.check_projection(r.base, span, seen),
            CompileType::List(l) => self.check_projection(l.element_type, span, seen),
            CompileType::Unit(u) => {
                if let Some(a) = &u.application {
                    for arg in a.arguments.clone() {
                        self.check_projection(arg, span, seen)
                    }
                }
            }
            _ => {}
        }
    }
    fn boolean(&mut self, ty: Ty, span: Span) {
        if let Some(t) = ty
            && !t.is_empty()
            && (self.generic(t).is_some() || t.is_base(self.s))
        {
            self.compatible(Some(self.s.get_base(DataType::Boolean, 8, false)), ty, span);
        }
    }
    // Equality may be written in either direction and can refer to another bound argument.
    fn distinct(&self, t: TypeIndex, other: TypeIndex) -> bool {
        let Some(id) = self.generic(t) else {
            return true;
        };
        let param = self.s.get_generic(id);
        if param.projection.is_some() || param.type_pack {
            return false;
        }
        let Some(summary) = self.summary(t) else {
            return true;
        };
        if let CompileType::Base(base) = self.s.get_type(other).unqualified(self.s) {
            return !summary.equals(&base.name());
        }
        !param.bound.as_ref().is_some_and(|b| {
            b.args.iter().enumerate().any(|(n, &a)| {
                !a.is_empty()
                    && a.unqualified_index(self.s) == other.unqualified_index(self.s)
                    && summary.equals(&format!("$arg{}", n + 1))
            })
        })
    }
    fn compatible(&mut self, expected: Ty, actual: Ty, span: Span) {
        let (Some(a), Some(b)) = (expected, actual) else {
            return;
        };
        if a.is_empty()
            || b.is_empty()
            || a.unqualified_index(self.s) == b.unqualified_index(self.s)
        {
            return;
        }
        let mismatch = match (
            self.s.get_type(a).unqualified(self.s),
            self.s.get_type(b).unqualified(self.s),
        ) {
            (CompileType::Base(x), CompileType::Base(y)) => {
                (x.data_type() == DataType::Boolean) != (y.data_type() == DataType::Boolean)
            }
            (CompileType::Generic(_), CompileType::Generic(_)) => {
                self.distinct(a, b) && self.distinct(b, a)
            }
            (CompileType::Generic(_), CompileType::Base(_)) => self.distinct(a, b),
            (CompileType::Base(_), CompileType::Generic(_)) => self.distinct(b, a),
            _ => false,
        };
        if mismatch {
            let display = |t: TypeIndex| {
                self.types
                    .iter()
                    .find(|(_, v)| **v == t)
                    .map(|(n, _)| n.clone())
                    .unwrap_or_else(|| t.format(self.s))
            };
            self.error(
                span,
                format!("Expected `{}`, found `{}`", display(a), display(b)),
            );
        }
    }
}

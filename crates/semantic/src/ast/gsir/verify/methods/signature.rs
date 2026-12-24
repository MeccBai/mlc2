//! Rebind a guaranteed signature in each capability's own declaration context.
//! In particular, never resolve a nested predicate's private aliases relative
//! to the function using that predicate.
use super::*;
use crate::ast::{
    capability,
    generic::GenericParameter,
    types::{callable, resolve_type_with_bindings},
};

fn arguments(
    c: &mut Config,
    s: &mut dyn Resolution,
    definition: &TempGeneric,
    values: Vec<TypeIndex>,
    id: GenericIndex,
    span: Span,
) -> Result<HashMap<String, TypeIndex>, String> {
    let values = pack::bind(
        c,
        values,
        definition.parameters.len(),
        constraints::declaration(id, s).variadic,
        span,
        s,
    )
    .ok_or("invalid capability arguments")?;
    let owner = values[0];
    let mut types: HashMap<_, _> = definition
        .parameters
        .iter()
        .map(|p| p.name.clone())
        .zip(values)
        .collect();
    types.insert("Self".into(), owner);
    Ok(types)
}

fn slot(
    c: &mut Config,
    s: &mut dyn Resolution,
    types: &HashMap<String, TypeIndex>,
    raw: &Spanned<TempType>,
) -> Result<TypeIndex, String> {
    match &raw.0 {
        TempType::Associated(_, inner) => return slot(c, s, types, inner),
        TempType::Path(path) if path.segments.len() == 1 => {
            let name = &path.segments[0];
            if name == "void" {
                return Ok(TypeIndex::empty());
            }
            if let Some(&ty) = types.get(name) {
                return Ok(ty);
            }
        }
        _ => {}
    }
    resolve_type_with_bindings(c, raw.clone(), s, types)
        .ok_or_else(|| format!("Cannot resolve interface type `{}`", raw.0.dump()))
}

fn local_type(
    c: &mut Config,
    s: &mut dyn Resolution,
    declaration: GenericIndex,
    owner: TypeIndex,
    map: &HashMap<String, TypeIndex>,
    local: &TempGenericParam,
) -> Result<TypeIndex, String> {
    let name = format!("$interface:{owner:?}:{declaration:?}:{:?}", local.name_span);
    // Keep the unique interning key separate from the source spelling.
    let mut parameter = GenericParameter::empty(local.name.clone());
    parameter.bound = constraints::bind(c, s, local, map);
    if local.constraint.is_some() && parameter.bound.is_none() {
        return Err("Invalid local interface constraint".into());
    }
    let id = s.edit_symbols().insert_parameter_instance(name, parameter);
    Ok(s.edit_symbols()
        .insert_type_instance(SymbolName::generic_type(id), CompileType::Generic(id)))
}

// A capability in a result position denotes an unnamed existential type.
// It has the same lifetime and identity rules as an explicit local variable.
fn result_type(
    c: &mut Config,
    s: &mut dyn Resolution,
    declaration: GenericIndex,
    owner: TypeIndex,
    map: &HashMap<String, TypeIndex>,
    raw: &Spanned<TempType>,
) -> Result<TypeIndex, String> {
    let (path, args) = match &raw.0 {
        TempType::Associated(_, inner) => return result_type(c, s, declaration, owner, map, inner),
        TempType::Path(path)
            if !(path.segments.len() == 1 && map.contains_key(&path.segments[0])) =>
        {
            (path, vec![])
        }
        TempType::Generic { base, args } => (base, args.clone()),
        _ => return slot(c, s, map, raw),
    };
    if constraints::find(c, path, s).is_none() {
        return slot(c, s, map, raw);
    }
    let local = TempGenericParam {
        name: String::new(),
        name_span: raw.1,
        constraint: Some((path.clone(), raw.1)),
        constraint_args: args,
        receiver_slot: None,
        specialization: None,
        const_type: None,
        argument_owner: None,
    };
    local_type(c, s, declaration, owner, map, &local)
}

impl Context<'_> {
    pub(super) fn requirement(
        &mut self,
        owner: TypeIndex,
        name: &str,
        op: Option<&Operator>,
        span: Span,
    ) -> Option<Signature> {
        let mut root = owner;
        loop {
            let parameter = self.s.get_generic(self.generic(root)?);
            if parameter.type_pack {
                return None;
            }
            let Some(projection) = &parameter.projection else {
                break;
            };
            root = *projection.types.first()?;
        }
        let Some(m) = self
            .summary(owner)
            .and_then(|summary| summary.invocation(name, op))
        else {
            let subject = self.display(owner);
            let what = op.map_or_else(
                || format!("method `{name}`"),
                |op| format!("operator `{op:?}`"),
            );
            self.error(
                span,
                format!("Type parameter `{subject}` requires {what} in every capability branch"),
            );
            return None;
        };
        let bound = self.invocation_bound(root, name, op)?;
        let mut values = vec![root];
        values.extend_from_slice(&bound.args);
        self.bind_signature(owner, &m, values, span)
    }

    // Bind both declarations in their own scopes, even when their type
    // parameters are named differently or declared in a different order.
    pub(in crate::ast::gsir::verify) fn call_signature_matches(
        &mut self,
        owner: TypeIndex,
        wanted: &capability::Method,
        args: Vec<TypeIndex>,
        span: Span,
    ) -> ProofResult {
        let op = Some(&Operator::Call);
        let Some(have) = self.summary(owner).and_then(|s| s.invocation("", op)) else {
            return ProofResult::Rejected;
        };
        if !wanted.accepts_call(&have) {
            return ProofResult::Rejected;
        }
        let Some(given) = self.requirement(owner, "", op, span) else {
            return ProofResult::Rejected;
        };
        let values = std::iter::once(owner).chain(args).collect();
        let Some(need) = self.bind_signature(owner, wanted, values, span) else {
            return ProofResult::Rejected;
        };
        given.prove(
            need,
            |t| self.is_spread(t),
            |a, b| a.same_argument(b, self.s),
        )
    }

    fn bind_signature(
        &mut self,
        owner: TypeIndex,
        m: &capability::Method,
        values: Vec<TypeIndex>,
        span: Span,
    ) -> Option<Signature> {
        let mut values = pack::expand(values, self.s);
        for (from, raw) in m.via.iter().rev() {
            let next = capability::scoped(self.c, self.s, *from, |c, s, def| {
                let map = arguments(c, s, def, values, *from, span)?;
                let args = raw
                    .iter()
                    .map(|t| slot(c, s, &map, t))
                    .collect::<Result<Vec<_>, _>>()?;
                Ok(pack::expand(args, s))
            });
            values = match next {
                Ok(v) => v,
                Err(reason) => {
                    self.error(span, reason);
                    return None;
                }
            };
        }
        let result = capability::scoped(self.c, self.s, m.declaration, |c, s, def| {
            let mut map = arguments(c, s, def, values, m.declaration, span)?;
            map.insert("Self".into(), owner);
            for alias in &m.aliases {
                let ty = callable::project(owner, alias.clone(), c, s, span)
                    .ok_or("Cannot project associated type")?;
                map.insert(alias.clone(), ty);
            }
            // Interface-local variables are existential. Repeated calls through
            // the same owner and declaration must see the same opaque type.
            for local in &m.locals {
                let ty = local_type(c, s, m.declaration, owner, &map, local)?;
                map.insert(local.name.clone(), ty);
            }
            let method = &m.signature;
            let mut params = Vec::new();
            for p in &method.params {
                params.push(slot(
                    c,
                    s,
                    &map,
                    p.ty.as_ref().ok_or("Missing interface parameter type")?,
                )?);
            }
            let result = method
                .return_type
                .as_ref()
                .map(|r| result_type(c, s, m.declaration, owner, &map, r))
                .transpose()?;
            Ok(Signature {
                params: pack::expand(params, s),
                env: method
                    .params
                    .iter()
                    .rev()
                    .take_while(|p| p.environment)
                    .count(),
                result: result.filter(|t| !t.is_empty()),
            })
        });
        match result {
            Ok(sig) => Some(sig),
            Err(reason) => {
                self.error(span, reason);
                None
            }
        }
    }
}

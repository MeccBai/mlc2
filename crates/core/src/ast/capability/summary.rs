//! Structural summaries use declaration order and do not distribute boolean products.
use super::*;
use crate::parser::out::ReceiverKind;
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Summary {
    pub must: Vec<Fact>,
    pub may: Vec<Fact>,
    proof: Proof,
    projections: HashMap<String, Summary>,
}
#[derive(Clone, Debug, PartialEq)]
enum Proof {
    All(Vec<Proof>),
    Either(Box<Proof>, Box<Proof>),
    Atom(Fact),
}
#[derive(Clone, Debug)]
pub(crate) struct Fact {
    target: String,
    key: String,
    signature: String,
    method: Option<std::sync::Arc<Method>>,
}
#[derive(Clone, Debug)]
pub(crate) struct Method {
    pub(crate) signature: TempInterfaceSymbol,
    pub(crate) declaration: GenericIndex,
    pub(crate) locals: Vec<TempGenericParam>,
    pub(crate) aliases: Vec<String>,
    // Edges are recorded from the declaring interface back to its consumer.
    pub(crate) via: Vec<(GenericIndex, Vec<Spanned<TempType>>)>,
    // Only direct parameter forwarding can invert a type argument here.
    forwarding: HashMap<String, usize>,
}
impl PartialEq for Fact {
    fn eq(&self, b: &Self) -> bool {
        self.target == b.target
            && self.key == b.key
            && self.signature == b.signature
            && self.method.as_ref().map(|m| m.signature.receiver)
                == b.method.as_ref().map(|m| m.signature.receiver)
    }
}
impl Fact {
    fn scalar_equality(&self, numeric: bool) -> bool {
        if self.key != "==" {
            return false;
        }
        let ty = if self.target == "$arg0" {
            &self.signature
        } else if self.signature == "$arg0" {
            &self.target
        } else {
            return false;
        };
        static SCALARS: std::sync::LazyLock<HashSet<String>> = std::sync::LazyLock::new(|| {
            crate::ast::types::BaseType::base_types()
                .into_iter()
                .filter_map(|(_, ty)| match ty {
                    CompileType::Base(b) => Some(b.name()),
                    _ => None,
                })
                .collect()
        });
        SCALARS.contains(ty) && (!numeric || ty != "bool")
    }

    fn supplies_scalar(&self, predicate: &str) -> bool {
        self.scalar_equality(false)
            || (self.target == "$arg0"
                && self.method.is_none()
                && (self.key == predicate
                    || matches!(
                        self.key.as_str(),
                        "is_integer" | "is_float" | "is_signed" | "min_bits" | "max_bits"
                    )))
    }

    fn implies(&self, required: &Self) -> bool {
        if self == required {
            return true;
        }
        if let (Some(given), Some(wanted)) = (&self.method, &required.method) {
            return self.target == required.target
                && self.signature == required.signature
                && matches!((tag(&wanted.signature),tag(&given.signature)),(Ok(Some(expected)),Ok(Some(actual))) if interface::call_compatible(&expected,&actual));
        }
        if self.method.is_none()
            && required.method.is_none()
            && required.target == "$arg0"
            && matches!(required.key.as_str(), "copy_able" | "send_able")
            && self.supplies_scalar(&required.key)
        {
            return true;
        }
        if self.target != required.target || self.key != required.key {
            return false;
        }
        let (Ok(actual), Ok(limit)) = (
            self.signature.parse::<u64>(),
            required.signature.parse::<u64>(),
        ) else {
            return false;
        };
        match self.key.as_str() {
            "min_bits" => actual >= limit,
            "max_bits" => actual <= limit,
            _ => false,
        }
    }

    fn new(target: String, key: impl Into<String>, signature: impl Into<String>) -> Self {
        Self {
            target,
            key: key.into(),
            signature: signature.into(),
            method: None,
        }
    }
}
impl Proof {
    // Retain the original boolean shape: projections mentioned in one arm
    // alone are not sufficient to grant unconditional access.
    fn project(&self, path: &str) -> Self {
        match self {
            Self::Atom(f) => {
                let mut f = f.clone();
                if f.key == "==" && f.signature == path {
                    std::mem::swap(&mut f.target, &mut f.signature);
                }
                let Some(suffix) = f
                    .target
                    .strip_prefix(path)
                    .filter(|s| s.is_empty() || s.starts_with("::"))
                else {
                    return Self::All(vec![]);
                };
                f.target = format!("$arg0{suffix}");
                Self::Atom(f)
            }
            Self::All(items) => Self::All(items.iter().map(|item| item.project(path)).collect()),
            Self::Either(a, b) => {
                Self::Either(Box::new(a.project(path)), Box::new(b.project(path)))
            }
        }
    }

    // Conjunction needs one proof of a property. Disjunction needs one in
    // every arm, even if the arms use different atoms (integer vs float).
    fn guarantees(&self, test: &impl Fn(&Fact) -> bool) -> bool {
        match self {
            Self::Atom(f) => test(f),
            Self::All(xs) => xs.iter().any(|x| x.guarantees(test)),
            Self::Either(a, b) => a.guarantees(test) && b.guarantees(test),
        }
    }

    fn forward(&mut self, from: GenericIndex, args: &[Spanned<TempType>]) {
        match self {
            Self::Atom(f) => {
                if let Some(m) = &mut f.method {
                    std::sync::Arc::make_mut(m).via.push((from, args.to_vec()));
                }
            }
            Self::All(xs) => xs.iter_mut().for_each(|x| x.forward(from, args)),
            Self::Either(a, b) => {
                a.forward(from, args);
                b.forward(from, args);
            }
        }
    }

    fn accepts(&self, given: &Self) -> bool {
        if let Self::Either(a, b) = given {
            return self.accepts(a) && self.accepts(b);
        }
        match self {
            Self::Atom(f) => given.guarantees(&|g| g.implies(f)),
            Self::All(xs) => xs.iter().all(|x| x.accepts(given)),
            Self::Either(a, b) => a.accepts(given) || b.accepts(given),
        }
    }
    fn facts(&self) -> Checked<(Vec<Fact>, Vec<Fact>)> {
        match self {
            Self::Atom(f) => Ok((vec![f.clone()], vec![f.clone()])),
            Self::Either(a, b) => {
                let (mut must, mut may) = a.facts()?;
                let (right, possible) = b.facts()?;
                must.retain(|f| right.contains(f));
                union(&mut may, possible);
                Ok((must, may))
            }
            Self::All(items) => {
                let (mut must, mut may) = (Vec::new(), Vec::new());
                for item in items {
                    let (facts, possible) = item.facts()?;
                    for fact in &facts {
                        if fact.method.is_some()
                            && must.iter().any(|m: &Fact| {
                                m.target == fact.target && m.key == fact.key && m != fact
                            })
                        {
                            return Err(format!("conflicting signatures for `{}`", fact.key));
                        }
                    }
                    union(&mut must, facts);
                    union(&mut may, possible);
                }
                Ok((must, may))
            }
        }
    }
}
fn union(out: &mut Vec<Fact>, facts: Vec<Fact>) {
    for f in facts {
        if !out.contains(&f) {
            out.push(f)
        }
    }
}
impl Summary {
    pub(crate) fn conjunction(&self, other: &Self) -> Checked<Self> {
        Self::from_proof(Proof::All(vec![self.proof.clone(), other.proof.clone()]))
    }

    fn from_proof(proof: Proof) -> Checked<Self> {
        let (must, may) = proof.facts()?;
        let mut projections = HashMap::new();
        for f in &must {
            if f.target == "$arg0"
                && let Some(alias) = f.key.strip_prefix("using ")
            {
                projections.insert(
                    alias.to_owned(),
                    Self::from_proof(proof.project(&format!("$arg0::{alias}")))?,
                );
            }
        }
        Ok(Self {
            proof,
            must,
            may,
            projections,
        })
    }

    pub(crate) fn projected(&self, member: &str) -> Option<&Summary> {
        self.projections.get(member)
    }

    // Equality is symmetric and transitive. Only edges proven across *all*
    // alternatives may participate in a substitution.
    pub(crate) fn equals(&self, symbol: &str) -> bool {
        if symbol == "$arg0" {
            return true;
        }
        if !self.must.iter().any(|f| f.key == "==") {
            return false;
        }
        let mut seen = HashSet::new();
        let mut queue = vec!["$arg0"];
        while let Some(current) = queue.pop() {
            if current == symbol {
                return true;
            }
            if !seen.insert(current) {
                continue;
            }
            for fact in self.must.iter().filter(|f| f.key == "==") {
                if current == fact.target {
                    queue.push(&fact.signature)
                } else if current == fact.signature {
                    queue.push(&fact.target)
                }
            }
        }
        false
    }
    pub(crate) fn predicate(&self, name: &str) -> bool {
        self.must
            .iter()
            .any(|fact| fact.target == "$arg0" && fact.key == name && fact.method.is_none())
    }
    pub(crate) fn associated(&self, name: &str) -> bool {
        self.predicate(&format!("using {name}"))
    }

    pub(crate) fn numeric(&self) -> bool {
        self.proof.guarantees(&|f| {
            f.scalar_equality(true)
                || f.target == "$arg0"
                    && f.method.is_none()
                    && matches!(f.key.as_str(), "is_integer" | "is_float")
        })
    }

    fn scalar_or(&self, predicate: &str) -> bool {
        self.proof.guarantees(&|f| f.supplies_scalar(predicate))
    }

    pub(crate) fn copyable(&self) -> bool {
        self.scalar_or("copy_able")
    }
    pub(crate) fn sendable(&self) -> bool {
        self.scalar_or("send_able")
    }

    pub(crate) fn invocation(
        &self,
        name: &str,
        op: Option<&Operator>,
    ) -> Option<std::sync::Arc<Method>> {
        self.must
            .iter()
            .filter(|f| f.target == "$arg0")
            .filter_map(|f| f.method.as_ref())
            .find(|m| {
                let found = tag(&m.signature).ok().flatten();
                match (op, found) {
                    (None, None) => m.signature.name == name,
                    (Some(expected), Some(found)) => {
                        *expected == found || (expected.is_call() && found.is_call())
                    }
                    _ => false,
                }
            })
            .cloned()
    }

    pub(crate) fn methods(&self) -> impl Iterator<Item = &TempInterfaceSymbol> {
        self.method_inferences().map(|(method, _, _)| method)
    }
    pub(crate) fn method_inferences(
        &self,
    ) -> impl Iterator<Item = (&TempInterfaceSymbol, GenericIndex, &HashMap<String, usize>)> {
        self.must
            .iter()
            .filter(|f| f.target == "$arg0")
            .filter_map(|f| f.method.as_deref())
            .map(|m| (&m.signature, m.declaration, &m.forwarding))
    }
    pub(crate) fn method(&self, name: &str) -> bool {
        self.methods()
            .any(|m| m.name == name && matches!(tag(m), Ok(None)))
    }
    pub(crate) fn operator(&self, op: &Operator) -> bool {
        self.methods()
            .any(|m| tag(m).ok().flatten().as_ref() == Some(op))
    }
    pub(crate) fn contains(&self, other: &Self) -> bool {
        self.proof == other.proof || other.proof.accepts(&self.proof)
    }
}
pub(crate) fn summary(c: &Config, s: &mut dyn Resolution, id: GenericIndex) -> Checked<Summary> {
    let args = (0..constraints::definition(id, s).parameters.len())
        .map(|n| format!("$arg{n}"))
        .collect();
    let proof = describe(c, s, id, args, &mut HashSet::new())?;
    Summary::from_proof(proof)
}
fn describe(
    c: &Config,
    s: &mut dyn Resolution,
    id: GenericIndex,
    args: Vec<String>,
    active: &mut HashSet<GenericIndex>,
) -> Checked<Proof> {
    if !active.insert(id) {
        if args.first().is_some_and(|t| t.contains("::")) {
            return Ok(Proof::Atom(Fact::new(
                args[0].clone(),
                format!("recursive:{id:?}"),
                args.join(","),
            )));
        }
        return Err(format!(
            "cyclic capability `{}`",
            constraints::definition(id, s).name
        ));
    }
    mlc_syntax::stack::instantiation(c.current_file());
    let result = scoped(c, s, id, |c, s, def| {
        let mut names = HashMap::new();
        for (i, p) in def.parameters.iter().enumerate() {
            let value = if i + 1 == def.parameters.len() && constraints::declaration(id, s).variadic
            {
                args[i..].join(",")
            } else {
                args[i].clone()
            };
            names.insert(p.name.clone(), value);
        }
        names.insert("Self".into(), names[&def.parameters[0].name].clone());
        let (expr, _) = def
            .expression
            .as_ref()
            .ok_or("missing capability expression")?;
        collect(expr, c, s, &names, &[], active, id)
    });
    active.remove(&id);
    result
}

type Names = HashMap<String, String>;
fn symbol(t: &TempType, names: &Names) -> String {
    match t {
        TempType::Path(p) if !p.segments.is_empty() => {
            let mut path = p.segments.clone();
            if let Some(alias) = names.get(&path[0]) {
                path[0] = alias.clone()
            }
            path.join("::")
        }
        TempType::Projection(base, name) => format!("{}::{name}", symbol(&base.0, names)),
        TempType::Reference { inner, mutable } => format!(
            "${}{}",
            if *mutable { "mut " } else { "" },
            symbol(&inner.0, names)
        ),
        TempType::Resource { inner } => format!("res<{}>", symbol(&inner.0, names)),
        TempType::Generic { base, args } => format!(
            "{}<{}>",
            base.segments.join("::"),
            args.iter()
                .map(|a| symbol(&a.0, names))
                .collect::<Vec<_>>()
                .join(",")
        ),
        TempType::Array { element, length } => format!("[{}:{length}]", symbol(&element.0, names)),
        TempType::Associated(slot, inner) => format!("'{} {}", slot, symbol(&inner.0, names)),
        _ => t.dump(),
    }
}

fn lookup(
    c: &Config,
    s: &dyn Resolution,
    path: &TempPath,
    arity: usize,
) -> Checked<Option<GenericIndex>> {
    let name = path.segments.join("::");
    if let Some(predicate) = constraints::predicate(c, path, s) {
        if predicate::arity(predicate) != arity {
            return Err(format!("wrong number of arguments to `{name}`"));
        }
        return Ok(None);
    }
    let id = constraints::find(c, path, s).ok_or_else(|| format!("unknown capability `{name}`"))?;
    let decl = constraints::declaration(id, s);
    let n = decl.syntax.parameters.len();
    if n == 0
        || if decl.variadic {
            arity + 1 < n
        } else {
            arity != n
        }
    {
        return Err(format!("wrong number of arguments to `{name}`"));
    }
    Ok(Some(id))
}

fn ensure_projection(t: &TempType, names: &Names, available: &[Fact]) -> Checked<()> {
    match t {
        TempType::Path(p) if p.segments.len() > 1 && names.contains_key(&p.segments[0]) => {
            let owner = &names[&p.segments[0]];
            let alias = &p.segments[1];
            if !available
                .iter()
                .any(|f| f.target == *owner && f.key == format!("using {alias}"))
            {
                return Err(format!(
                    "declare `using {alias}` before projecting `{}`",
                    t.dump()
                ));
            }
        }
        TempType::Reference { inner, .. }
        | TempType::Associated(_, inner)
        | TempType::Resource { inner } => ensure_projection(&inner.0, names, available)?,
        TempType::Generic { args, .. } => {
            for arg in args {
                ensure_projection(&arg.0, names, available)?
            }
        }
        _ => (),
    }
    Ok(())
}

fn collect(
    expr: &Expr,
    c: &Config,
    s: &mut dyn Resolution,
    names: &Names,
    available: &[Fact],
    active: &mut HashSet<GenericIndex>,
    declaration: GenericIndex,
) -> Checked<Proof> {
    Ok(match expr {
        Expr::And(a, b) => {
            let lhs = collect(&a.0, c, s, names, available, active, declaration)?;
            let mut extended = available.to_vec();
            union(&mut extended, lhs.facts()?.0);
            Proof::All(vec![
                lhs,
                collect(&b.0, c, s, names, &extended, active, declaration)?,
            ])
        }
        Expr::Or(a, b) => Proof::Either(
            Box::new(collect(&a.0, c, s, names, available, active, declaration)?),
            Box::new(collect(&b.0, c, s, names, available, active, declaration)?),
        ),
        Expr::Call(path, args) => {
            for (t, _) in args {
                ensure_projection(t, names, available)?
            }
            let raw_args = args;
            let mut args = args
                .iter()
                .map(|(t, _)| symbol(t, names))
                .collect::<Vec<_>>();
            match lookup(c, s, path, args.len())? {
                Some(id) => {
                    let mut proof = describe(c, s, id, args, active)?;
                    proof.forward(declaration, raw_args);
                    proof
                }
                None => Proof::Atom(Fact::new(
                    args.remove(0),
                    constraints::predicate(c, path, s).unwrap(),
                    args.join(","),
                )),
            }
        }
        Expr::Equal(a, b) => {
            ensure_projection(&a.0, names, available)?;
            ensure_projection(&b.0, names, available)?;
            Proof::Atom(Fact::new(symbol(&a.0, names), "==", symbol(&b.0, names)))
        }
        Expr::All {
            source,
            members,
            predicate,
        } => {
            ensure_projection(&source.0, names, available)?;
            let (path, args) = path_type(&predicate.0).ok_or("expected a capability for all")?;
            let id = lookup(c, s, path, args.len() + 1)?;
            Proof::Atom(Fact::new(
                symbol(&source.0, names),
                if *members { "all members" } else { "all" },
                format!("{id:?}:{}", symbol(&predicate.0, names)),
            ))
        }
        Expr::Interface {
            target,
            parameters,
            requirements,
        } => {
            ensure_projection(&target.0, names, available)?;
            let owner = symbol(&target.0, names);
            let mut context = names.clone();
            context.insert("Self".into(), owner.clone());
            for (i, p) in parameters.iter().enumerate() {
                if context.contains_key(&p.name) {
                    return Err(format!("duplicate local type `{}`", p.name));
                }
                let bound = if let Some((path, _)) = &p.constraint {
                    lookup(c, s, path, p.constraint_args.len() + 1)?;
                    path.segments.join("::")
                } else {
                    String::new()
                };
                context.insert(p.name.clone(), format!("$local{i}:{bound}"));
            }
            let mut facts = Vec::new();
            let mut aliases = Vec::new();
            let mut scope = available.to_vec();
            for (rule, _) in requirements {
                let fact = match rule {
                    TempConstraints::Using(name) => {
                        context.insert(name.clone(), format!("{owner}::{name}"));
                        aliases.push(name.clone());
                        Fact::new(owner.clone(), format!("using {name}"), "")
                    }
                    TempConstraints::Interface(m) => {
                        let op = tag(m)?;
                        if !m.generics.is_empty() {
                            return Err("declare local type parameters on interface".into());
                        }
                        if let Some(op) = op
                            && op.is_call()
                            && !matches!(
                                (op, m.receiver),
                                (Operator::Call, ReceiverKind::Shared)
                                    | (Operator::CallMut, ReceiverKind::Exclusive)
                                    | (
                                        Operator::CallOnce,
                                        ReceiverKind::Value | ReceiverKind::MutableValue
                                    )
                            )
                        {
                            return Err("invalid Call requirement receiver".into());
                        }
                        let mut params = Vec::new();
                        for p in &m.params {
                            let ty = &p.ty.as_ref().ok_or("missing interface parameter type")?.0;
                            ensure_projection(ty, &context, &scope)?;
                            params.push(symbol(ty, &context));
                        }
                        if let Some((ty, _)) = &m.return_type {
                            ensure_projection(ty, &context, &scope)?
                        }
                        let result = m.return_type.as_ref().map(|t| symbol(&t.0, &context));
                        let mut fact = Fact::new(
                            owner.clone(),
                            method_key(m),
                            format!("{:?}({params:?})->{result:?}", m.receiver_slot),
                        );
                        let forwarding = context
                            .iter()
                            .filter_map(|(name, value)| {
                                Some((name.clone(), value.strip_prefix("$arg")?.parse().ok()?))
                            })
                            .collect();
                        fact.method = Some(std::sync::Arc::new(Method {
                            signature: m.clone(),
                            declaration,
                            forwarding,
                            aliases: aliases.clone(),
                            locals: parameters.clone(),
                            via: Vec::new(),
                        }));
                        fact
                    }
                    _ => return Err("invalid interface requirement".into()),
                };
                scope.push(fact.clone());
                facts.push(Proof::Atom(fact));
            }
            Proof::All(facts)
        }
    })
}

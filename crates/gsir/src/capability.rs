//! Structural capability proofs parameterized by the compiler's declaration identity.
use mlc_syntax::{
    operators::Operator,
    parser::out::{Spanned, TempGenericParam, TempInterfaceSymbol, TempType},
};
use std::collections::{HashMap, HashSet};
pub(crate) type Checked<T> = Result<T, String>;
const OPERATOR_TAGS: &[(&str, Operator)] = &[
    ("Call", Operator::Call),
    ("CallMut", Operator::CallMut),
    ("CallOnce", Operator::CallOnce),
    ("Deref", Operator::Dereference),
    ("DerefMut", Operator::DerefMut),
    ("Index", Operator::Index),
    ("IndexMut", Operator::IndexMut),
    ("Add", Operator::Add),
    ("Sub", Operator::Subtract),
    ("Mul", Operator::Multiply),
    ("Div", Operator::Divide),
    ("Mod", Operator::Remainder),
    ("Eq", Operator::Equal),
    ("NotEq", Operator::NotEqual),
    ("Great", Operator::Greater),
    ("Less", Operator::Less),
    ("GreatEq", Operator::GreaterOrEqual),
    ("LessEq", Operator::LessOrEqual),
];

pub fn operator_tag(name: &str) -> Option<Operator> {
    OPERATOR_TAGS
        .iter()
        .find(|(tag, _)| *tag == name)
        .map(|(_, op)| op.clone())
}

pub fn operator_name(op: &Operator) -> &'static str {
    OPERATOR_TAGS
        .iter()
        .find(|(_, candidate)| candidate == op)
        .expect("declared overload tag")
        .0
}

pub fn call_compatible(expected: &Operator, actual: &Operator) -> bool {
    matches!(
        (expected, actual),
        (
            Operator::Call | Operator::CallMut | Operator::CallOnce,
            Operator::Call
        ) | (Operator::CallMut | Operator::CallOnce, Operator::CallMut)
            | (Operator::CallOnce, Operator::CallOnce)
    )
}

pub fn tag(m: &TempInterfaceSymbol) -> Checked<Option<Operator>> {
    let mut tag = None;
    for attr in &m.attributes {
        let Some(name) = attr
            .strip_prefix("operator(")
            .and_then(|n| n.strip_suffix(')'))
        else {
            return Err(format!(
                "unsupported interface requirement attribute `{attr}`"
            ));
        };
        if tag.is_some() {
            return Err("duplicate operator requirement".into());
        }
        tag = Some(operator_tag(name).ok_or_else(|| format!("unknown operator `{name}`"))?);
    }
    Ok(tag)
}
#[derive(Clone, Debug, PartialEq)]
pub struct Summary<Id> {
    pub must: Vec<Fact<Id>>,
    pub may: Vec<Fact<Id>>,
    proof: Proof<Id>,
    projections: HashMap<String, Summary<Id>>,
}
// Not a legal associated-type identifier, so the two projection kinds stay distinct.
pub(crate) const CALL_RESULT: &str = "#return";
#[derive(Clone, Debug, PartialEq)]
pub enum Proof<Id> {
    All(Vec<Proof<Id>>),
    Either(Box<Proof<Id>>, Box<Proof<Id>>),
    Atom(Fact<Id>),
}
#[derive(Clone, Debug)]
pub struct Fact<Id> {
    pub target: String,
    pub key: String,
    pub signature: String,
    pub method: Option<std::sync::Arc<Method<Id>>>,
}
#[derive(Clone, Debug)]
pub struct Method<Id> {
    pub signature: TempInterfaceSymbol,
    pub declaration: Id,
    pub locals: Vec<TempGenericParam>,
    pub aliases: Vec<String>,
    // Edges are recorded from the declaring interface back to its consumer.
    pub via: Vec<(Id, Vec<Spanned<TempType>>)>,
    // Only direct parameter forwarding can invert a type argument here.
    pub forwarding: HashMap<String, usize>,
}
impl<Id> PartialEq for Fact<Id> {
    fn eq(&self, b: &Self) -> bool {
        self.target == b.target
            && self.key == b.key
            && self.signature == b.signature
            && self.method.as_ref().map(|m| m.signature.receiver)
                == b.method.as_ref().map(|m| m.signature.receiver)
    }
}
impl<Id: Copy + Eq> Fact<Id> {
    fn equal_scalar(&self) -> Option<mlc_core::DataType> {
        if self.key != "==" {
            return None;
        }
        let ty = if self.target == "$arg0" {
            &self.signature
        } else if self.signature == "$arg0" {
            &self.target
        } else {
            return None;
        };
        static SCALARS: std::sync::LazyLock<HashMap<String, mlc_core::DataType>> =
            std::sync::LazyLock::new(|| {
                mlc_core::BaseType::base_types()
                    .into_iter()
                    .map(|(_, ty)| (ty.name(), ty.data_type()))
                    .collect()
            });
        SCALARS.get(ty).cloned()
    }

    fn supplies_scalar(&self, predicate: &str) -> bool {
        self.equal_scalar().is_some()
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
        // Equalities and built-in predicates provide the same evidence when
        // forwarding a type to another capability.
        if required.target == "$arg0" && required.method.is_none() {
            match required.key.as_str() {
                "is_integer" if self.equal_scalar() == Some(mlc_core::DataType::Integer) => {
                    return true;
                }
                "is_float" if self.equal_scalar() == Some(mlc_core::DataType::Float) => {
                    return true;
                }
                _ => {}
            }
        }
        if let (Some(given), Some(wanted)) = (&self.method, &required.method) {
            return self.target == required.target
                && self.signature == required.signature
                && matches!((tag(&wanted.signature),tag(&given.signature)),(Ok(Some(expected)),Ok(Some(actual))) if call_compatible(&expected,&actual));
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

    pub fn new(target: String, key: impl Into<String>, signature: impl Into<String>) -> Self {
        Self {
            target,
            key: key.into(),
            signature: signature.into(),
            method: None,
        }
    }
}
impl<Id: Copy + Eq> Proof<Id> {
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
    fn guarantees(&self, test: &impl Fn(&Fact<Id>) -> bool) -> bool {
        match self {
            Self::Atom(f) => test(f),
            Self::All(xs) => xs.iter().any(|x| x.guarantees(test)),
            Self::Either(a, b) => a.guarantees(test) && b.guarantees(test),
        }
    }

    pub fn forward(&mut self, from: Id, args: &[Spanned<TempType>]) {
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
    pub fn facts(&self) -> Checked<(Vec<Fact<Id>>, Vec<Fact<Id>>)> {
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
                            && must.iter().any(|m: &Fact<Id>| {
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
pub fn union<Id: Copy + Eq>(out: &mut Vec<Fact<Id>>, facts: Vec<Fact<Id>>) {
    for f in facts {
        if !out.contains(&f) {
            out.push(f)
        }
    }
}
impl<Id: Copy + Eq> Summary<Id> {
    pub fn conjunction(&self, other: &Self) -> Checked<Self> {
        Self::from_proof(Proof::All(vec![self.proof.clone(), other.proof.clone()]))
    }

    pub fn from_proof(proof: Proof<Id>) -> Checked<Self> {
        let (must, may) = proof.facts()?;
        let mut projections = HashMap::new();
        // A numeric guarantee can come from different facts in each arm.
        // Project the full proof, rather than intersecting its atoms first.
        let result = format!("$arg0::{CALL_RESULT}");
        if may.iter().any(|f| f.target.starts_with(&result)) {
            projections.insert(
                CALL_RESULT.into(),
                Self::from_proof(proof.project(&result))?,
            );
        }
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

    pub fn projected(&self, member: &str) -> Option<&Summary<Id>> {
        self.projections.get(member)
    }

    pub fn call_result(&self) -> Option<&Summary<Id>> {
        self.projected(CALL_RESULT)
    }

    // Equality is symmetric and transitive. Only edges proven across *all*
    // alternatives may participate in a substitution.
    pub fn equals(&self, symbol: &str) -> bool {
        self.equals_any(|other| other == symbol)
    }

    /// A disjunction can guarantee membership without agreeing on a single
    /// type. Only unconditional equalities may be reused outside their arm.
    pub fn equals_any(&self, matches: impl Fn(&str) -> bool) -> bool {
        if matches("$arg0") {
            return true;
        }
        if !self.may.iter().any(|f| f.key == "==") {
            return false;
        }
        let mut seen = HashSet::new();
        let mut queue = vec!["$arg0"];
        while let Some(current) = queue.pop() {
            if matches(current) {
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
        self.proof.guarantees(&|fact| {
            fact.key == "=="
                && ((seen.contains(fact.target.as_str()) && matches(&fact.signature))
                    || (seen.contains(fact.signature.as_str()) && matches(&fact.target)))
        })
    }
    pub fn predicate(&self, name: &str) -> bool {
        self.must
            .iter()
            .any(|fact| fact.target == "$arg0" && fact.key == name && fact.method.is_none())
    }
    pub fn associated(&self, name: &str) -> bool {
        self.predicate(&format!("using {name}"))
    }

    pub fn numeric(&self) -> bool {
        self.proof.guarantees(&|f| {
            matches!(
                f.equal_scalar(),
                Some(mlc_core::DataType::Integer | mlc_core::DataType::Float)
            ) || f.target == "$arg0"
                && f.method.is_none()
                && matches!(f.key.as_str(), "is_integer" | "is_float")
        })
    }

    pub fn integer(&self) -> bool {
        self.proof.guarantees(&|f| {
            f.equal_scalar() == Some(mlc_core::DataType::Integer)
                || f.target == "$arg0" && f.method.is_none() && f.key == "is_integer"
        })
    }

    fn scalar_or(&self, predicate: &str) -> bool {
        self.proof.guarantees(&|f| f.supplies_scalar(predicate))
    }

    pub fn copyable(&self) -> bool {
        self.scalar_or("copy_able")
    }
    pub fn sendable(&self) -> bool {
        self.scalar_or("send_able")
    }

    pub fn invocation(
        &self,
        name: &str,
        op: Option<&Operator>,
    ) -> Option<std::sync::Arc<Method<Id>>> {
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

    pub fn methods(&self) -> impl Iterator<Item = &TempInterfaceSymbol> {
        self.method_inferences().map(|(method, _, _)| method)
    }
    pub fn method_inferences(
        &self,
    ) -> impl Iterator<Item = (&TempInterfaceSymbol, Id, &HashMap<String, usize>)> {
        self.must
            .iter()
            .filter(|f| f.target == "$arg0")
            .filter_map(|f| f.method.as_deref())
            .map(|m| (&m.signature, m.declaration, &m.forwarding))
    }
    pub fn method(&self, name: &str) -> bool {
        self.methods()
            .any(|m| m.name == name && matches!(tag(m), Ok(None)))
    }
    pub fn operator(&self, op: &Operator) -> bool {
        self.methods()
            .any(|m| tag(m).ok().flatten().as_ref() == Some(op))
    }
    pub fn contains(&self, other: &Self) -> bool {
        self.proof == other.proof || other.proof.accepts(&self.proof)
    }
}
impl<Id: Copy + Eq> Method<Id> {
    pub fn accepts_call(&self, actual: &Self) -> bool {
        matches!((tag(&self.signature),tag(&actual.signature)), (Ok(Some(expected)),Ok(Some(given))) if call_compatible(&expected,&given))
    }
}

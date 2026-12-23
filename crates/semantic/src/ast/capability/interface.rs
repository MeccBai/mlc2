use super::*;
use crate::ast::types::CompilerTypes;
use crate::ast::{
    attribute::{FuncAttribute, validate::unit_origin},
    symbols::resolver::associated_candidate,
    types::base_type::DataType,
};
use crate::parser::out::ReceiverKind;
pub(super) use mlc_gir::capability::call_compatible;
use mlc_gir::interface::{self as gir, ScalarResult};
type Implementation = (InterfaceIndex, Option<Substitution>);
type Signature = gir::Signature<CompilerTypes, Implementation>;

struct Site<'a> {
    env: &'a mut Env,
    config: &'a mut Config,
    symbols: &'a mut (dyn Resolution + 'a),
    span: Span,
}
impl<'a> gir::Host<CompilerTypes> for Site<'a> {
    type Arena = dyn Resolution + 'a;
    type Evidence = Implementation;
    fn arena(&self) -> &Self::Arena {
        self.symbols
    }
    fn arena_mut(&mut self) -> &mut Self::Arena {
        self.symbols
    }
    fn bindings(&self) -> &mlc_gir::proof::Bindings<TypeIndex> {
        self.env
    }
    fn bindings_mut(&mut self) -> &mut mlc_gir::proof::Bindings<TypeIndex> {
        self.env
    }
    fn resolve(&mut self, ty: &Spanned<TempType>) -> Checked<TypeIndex> {
        resolve(self.env, self.config, self.symbols, ty)
    }
    fn associated(&self, owner: TypeIndex, name: &str) -> Checked<TypeIndex> {
        associated(owner, name, self.symbols)
    }
    fn signature(&mut self, owner: TypeIndex, method: &TempInterfaceSymbol) -> Checked<Signature> {
        signature(
            self.env,
            self.config,
            self.symbols,
            owner,
            method,
            self.span,
        )
    }
    fn is_capability(&self, path: &TempPath) -> bool {
        constraints::find(self.config, path, self.symbols).is_some()
            || constraints::predicate(self.config, path, self.symbols).is_some()
    }
    fn check_capability(
        &mut self,
        path: &TempPath,
        args: &[Spanned<TempType>],
        ty: TypeIndex,
        span: Span,
    ) -> Checked<()> {
        call(
            self.env,
            self.config,
            self.symbols,
            path,
            args,
            Some(ty),
            span,
        )
        .map(|_| ())
    }
    fn arguments(unit: &crate::ast::types::UnitType) -> Option<&[TypeIndex]> {
        unit.application
            .as_ref()
            .map(|app| app.arguments.as_slice())
    }
    fn contains_function(&self, ty: TypeIndex) -> bool {
        ty.contains_function_pointer(self.symbols)
    }
    fn accepts(&self, target: TypeIndex, source: TypeIndex) -> bool {
        target.type_check(false, &source, self.symbols)
    }
    fn same_argument(&self, lhs: TypeIndex, rhs: TypeIndex) -> bool {
        lhs.same_argument(rhs, self.symbols)
    }
}
pub(crate) fn inference_signature(
    c: &mut Config,
    s: &mut dyn Resolution,
    owner: TypeIndex,
    method: &TempInterfaceSymbol,
    span: Span,
) -> Option<(Vec<TypeIndex>, Option<TypeIndex>)> {
    if owner.is_empty() {
        return None;
    }
    let owner = owner.unqualified_index(s);
    let sig = signature(&Env::default(), c, s, owner, method, span).ok()?;
    Some((sig.params, sig.ret))
}

pub(super) fn interface(
    env: &Env,
    c: &mut Config,
    s: &mut dyn Resolution,
    target: &Spanned<TempType>,
    parameters: &[TempGenericParam],
    requirements: &[Spanned<TempConstraints>],
    span: Span,
) -> Checked<Methods> {
    let subject = resolve(env, c, s, target)?;
    if subject.is_empty() {
        return Err("void has no interface".into());
    }
    let owner = subject.unqualified_index(s);
    let mut local = env.clone();
    local.types.insert("Self".into(), subject);
    local.marks.insert("Self".into(), env.slots(&target.0));
    let methods = gir::verify(
        &mut Site {
            env: &mut local,
            config: c,
            symbols: s,
            span,
        },
        owner,
        parameters,
        requirements,
    )?;
    mlc_gir::evaluate::bounds(&mut ProofHost { c, s, span }, &local, parameters)?;
    Ok(methods)
}

fn signature(
    env: &Env,
    c: &mut Config,
    s: &mut dyn Resolution,
    owner: TypeIndex,
    method: &TempInterfaceSymbol,
    span: Span,
) -> Checked<Signature> {
    let op = tag(method)?;
    if let Some(op) = &op {
        if op.is_call()
            && let CompileType::Function(f) = s.get_type(owner).unqualified(s)
        {
            if f.variadic {
                return Err("expected a fixed function signature".into());
            }
            return Ok(Signature {
                receiver: None,
                params: f.params.clone(),
                ret: f.returns,
                contract: f.contract.clone(),
                implementation: None,
            });
        }
        // A native array has no named indexing method. Its index type
        // comes from the required signature, not from the element size.
        if matches!(op, Operator::Index | Operator::IndexMut)
            && matches!(s.get_type(owner).unqualified(s), CompileType::List(_))
        {
            let mutable = *op == Operator::IndexMut;
            let receiver = if mutable {
                ReceiverKind::Exclusive
            } else {
                ReceiverKind::Shared
            };
            let [param] = method.params.as_slice() else {
                return Err("array indexing requires a single integer argument".into());
            };
            if method.receiver != receiver || param.environment {
                return Err("invalid array indexing signature".into());
            }
            let index = resolve(env, c, s, param.ty.as_ref().ok_or("missing index type")?)?;
            let projection = (!index.is_empty())
                .then(|| crate::ast::linear::check::index_projection(owner, index, mutable, s))
                .flatten()
                .ok_or("array indexing requires an integer")?;
            return Ok(Signature {
                receiver: Some(owner.make_ref(s, mutable)),
                params: vec![index],
                ret: Some(projection.ty),
                contract: Contract::default(),
                implementation: None,
            });
        }
        if let CompileType::Base(base) = s.get_type(owner).unqualified(s)
            && let Some(result) = gir::scalar_result(base.data_type(), op, method.receiver)
        {
            let ret = match result {
                ScalarResult::Boolean => s.get_base(DataType::Boolean, 8, true),
                ScalarResult::Operand => owner,
            };
            let borrowed = owner.make_ref(s, false);
            let arg = if method
                .params
                .first()
                .and_then(|p| p.ty.as_ref())
                .is_some_and(|t| matches!(plain(&t.0), TempType::Reference { .. }))
            {
                borrowed
            } else {
                owner
            };
            return Ok(Signature {
                receiver: Some(borrowed),
                params: vec![arg],
                ret: Some(ret),
                contract: Contract::default(),
                implementation: None,
            });
        }
    }
    let candidate = match &op {
        Some(op) => {
            let (file, name) = unit_origin(owner, s).ok_or("operator not found")?;
            let key = if op.is_call() {
                Operator::Call
            } else {
                op.clone()
            };
            match s
                .symbols_in(file)
                .operators()
                .get(&(name.to_owned(), key))
                .map(Vec::as_slice)
            {
                Some([one]) => Some(*one),
                Some([_, _, ..]) => return Err("ambiguous operator".into()),
                _ => None,
            }
        }
        None => associated_candidate(owner, &method.name, s),
    };
    let (index, generic) = candidate.ok_or("was not found")?;
    let actual = s.get_interface(index, generic).clone();
    if !actual.public
        || index.file_id() != env.consumer.unwrap_or_else(|| c.file_id()) && !actual.exported
    {
        return Err("required method is not publicly accessible".into());
    }
    let actual_op = actual.attributes.iter().find_map(|a| match a {
        FuncAttribute::Operator(tag) => Some(tag),
        _ => None,
    });
    gir::check_receiver(method.receiver, op.as_ref(), actual.receiver, actual_op)?;
    let mut map = Substitution::new();
    let mut probe = c.worker();
    if generic {
        crate::infer::generics::infer(actual.owner, owner, &mut map, &actual.generic_map, s)
            .map_err(|_| "cannot bind receiver")?;
        if actual
            .generics
            .iter()
            .any(|name| !map.contains_key(&actual.generic_map[name]))
        {
            let mut expected = vec![];
            for p in &method.params {
                let ty = resolve(
                    env,
                    c,
                    s,
                    p.ty.as_ref().ok_or("missing expected parameter type")?,
                )?;
                expected.push(ty);
            }
            let expected = pack::expand(expected, s);
            let mut next = 0;
            for &(pattern, _) in &actual.params {
                if let Some(id) = pack::parameter(pattern, s) {
                    if next > expected.len() {
                        return Err("too few parameters".into());
                    }
                    map.entry(id)
                        .or_insert_with(|| pack::intern(expected[next..].to_vec(), s));
                    break;
                }
                if let Some(&arg) = expected.get(next) {
                    crate::infer::generics::infer(pattern, arg, &mut map, &actual.generic_map, s)
                        .map_err(|_| "cannot bind argument type")?;
                }
                next += 1;
            }
        }
        for name in &actual.generics {
            let id = actual.generic_map[name];
            let ty = *map
                .get(&id)
                .ok_or_else(|| format!("cannot infer method parameter `{name}`"))?;
            constraints::check(&mut probe, s, id, ty, &map, span)?;
        }
    }
    let mut subst = |ty: TypeIndex| {
        if generic && ty.is_generic(s) {
            ty.instantiation(&mut probe, &map, s, None, span)
                .ok_or_else(|| "cannot instantiate method signature".to_owned())
        } else {
            Ok(ty)
        }
    };
    let mut params = actual
        .params
        .iter()
        .map(|(ty, _)| subst(*ty))
        .collect::<Checked<Vec<_>>>()?;
    let ret = actual
        .ret_type
        .map(&mut subst)
        .transpose()?
        .filter(|t| !t.is_empty());
    let receiver = actual.receiver_type.map(subst).transpose()?;
    let mut contract = actual.contract;
    if let Some(r) = receiver {
        params.insert(0, r)
    }
    let mut params = pack::expand_params(params, &mut contract, s);
    if receiver.is_some() {
        params.remove(0);
    }
    Ok(Signature {
        receiver,
        params,
        ret,
        contract,
        implementation: Some((index, generic.then_some(map))),
    })
}

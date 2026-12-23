use super::*;
use crate::ast::{
    attribute::{FuncAttribute, validate::unit_origin},
    symbols::resolver::associated_candidate,
    types::base_type::DataType,
};
use crate::parser::out::ReceiverKind;
use std::collections::HashSet;

pub(super) fn call_compatible(expected: &Operator, actual: &Operator) -> bool {
    matches!(
        (expected, actual),
        (
            Operator::Call | Operator::CallMut | Operator::CallOnce,
            Operator::Call
        ) | (Operator::CallMut | Operator::CallOnce, Operator::CallMut)
            | (Operator::CallOnce, Operator::CallOnce)
    )
}

struct Signature {
    receiver: Option<TypeIndex>,
    params: Vec<TypeIndex>,
    ret: Option<TypeIndex>,
    contract: Contract,
    implementation: Option<(InterfaceIndex, Option<Substitution>)>,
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
    let sig = Env::default().signature(c, s, owner, method, span).ok()?;
    Some((sig.params, sig.ret))
}

impl Env {
    pub(super) fn interface(
        &mut self,
        c: &mut Config,
        s: &mut dyn Resolution,
        target: &Spanned<TempType>,
        parameters: &[TempGenericParam],
        requirements: &[Spanned<TempConstraints>],
        span: Span,
    ) -> Checked<Methods> {
        let subject = self.resolve(c, s, target)?;
        if subject.is_empty() {
            return Err("void has no interface".into());
        }
        let owner = subject.unqualified_index(s);
        let mut local = self.clone();
        local.types.insert("Self".into(), subject);
        local.marks.insert("Self".into(), self.slots(&target.0));
        let names = parameters
            .iter()
            .map(|p| p.name.as_str())
            .collect::<HashSet<_>>();
        let mut methods = Methods::new();
        for (rule, _) in requirements {
            match rule {
                TempConstraints::Using(name) => {
                    let ty = associated(owner, name, s)?;
                    local.types.insert(name.clone(), ty);
                }
                TempConstraints::Interface(method) => {
                    let key = method_key(method);
                    let sig = local.signature(c, s, owner, method, span).map_err(|msg| {
                        format!("required interface `{}::{key}` {msg}", owner.format(s))
                    })?;
                    local.compare(c, s, method, &sig, &names).map_err(|msg| {
                        format!("required interface `{}::{key}` {msg}", owner.format(s))
                    })?;
                    if let Some(implementation) = sig.implementation {
                        methods.insert((owner, key), implementation);
                    }
                }
                _ => return Err("unsupported interface requirement".into()),
            }
        }
        local.bounds(c, s, parameters, span)?;
        Ok(methods)
    }

    fn signature(
        &self,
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
                let index = self.resolve(c, s, param.ty.as_ref().ok_or("missing index type")?)?;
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
            let number = owner.is_float(s) || owner.is_integer(s);
            let comparable = number
                || matches!(s.get_type(owner).unqualified(s),CompileType::Base(b) if b.data_type()==DataType::Boolean)
                    && matches!(op, Operator::Equal | Operator::NotEqual);
            if method.receiver == ReceiverKind::Shared
                && (op.is_comparison() && comparable
                    || number
                        && matches!(
                            op,
                            Operator::Add
                                | Operator::Subtract
                                | Operator::Divide
                                | Operator::Multiply
                                | Operator::Remainder
                        ))
            {
                let ret = if op.is_comparison() {
                    s.get_base(DataType::Boolean, 8, true)
                } else {
                    owner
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
                    .table(file)
                    .operator_interfaces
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
            || index.file_id() != self.consumer.unwrap_or_else(|| c.file_id()) && !actual.exported
        {
            return Err("required method is not publicly accessible".into());
        }
        let compatible = if let Some(op) = &op
            && op.is_call()
        {
            let actual_op = actual.attributes.iter().find_map(|attr| {
                if let FuncAttribute::Operator(tag) = attr {
                    Some(tag)
                } else {
                    None
                }
            });
            actual_op.is_some_and(|actual| call_compatible(op, actual))
        } else {
            actual.receiver == method.receiver
        };
        if !compatible {
            return Err("incompatible receiver".into());
        }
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
                    let ty = self.resolve(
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
                        crate::infer::generics::infer(
                            pattern,
                            arg,
                            &mut map,
                            &actual.generic_map,
                            s,
                        )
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

    fn compare(
        &mut self,
        c: &mut Config,
        s: &mut dyn Resolution,
        method: &TempInterfaceSymbol,
        sig: &Signature,
        locals: &HashSet<&str>,
    ) -> Checked<()> {
        let mut expected = Contract::default();
        if method.receiver.present() {
            let marks = method
                .receiver_slot
                .map(|x| vec![(0, x)])
                .unwrap_or_else(|| self.marks["Self"].first().cloned().unwrap_or_default());
            if sig.receiver.is_none() {
                if !marks.is_empty() {
                    return Err("a function pointer has no Self source".into());
                }
            } else {
                expected.inputs.push(marks);
            }
        }
        let mut actual = sig.params.iter().copied();
        for p in &method.params {
            let ty = p.ty.as_ref().ok_or("missing required parameter type")?;
            let slots = self.slots(&ty.0);
            if let Some(id) = bare(&ty.0).and_then(|n| self.types.get(n)).copied()
                && !id.is_empty()
                && let CompileType::TypePack(items) = s.get_type(id)
            {
                for (i, item) in items.iter().enumerate() {
                    let t = actual.next().ok_or("too few arguments")?;
                    if !item.same_argument(t, s) {
                        return Err("type pack argument mismatch".into());
                    }
                    expected
                        .inputs
                        .push(slots.get(i).cloned().unwrap_or_default());
                }
            } else {
                let t = actual.next().ok_or("too few arguments")?;
                self.check_type(c, s, ty, Some(t), locals, true)?;
                expected
                    .inputs
                    .push(slots.first().cloned().unwrap_or_default());
            }
        }
        if actual.next().is_some() {
            return Err("too many arguments".into());
        }
        if let Some(ty) = &method.return_type {
            self.check_type(c, s, ty, sig.ret, locals, false)?;
            expected.output = self.slots(&ty.0).first().cloned().unwrap_or_default();
        } else if sig.ret.is_some() {
            return Err("expected void".into());
        }
        while expected.inputs.last().is_some_and(Vec::is_empty) {
            expected.inputs.pop();
        }
        if !sig.contract.fits(
            &expected,
            sig.receiver
                .iter()
                .copied()
                .chain(sig.params.iter().copied())
                .map(Some),
            sig.ret,
            s,
        ) {
            return Err("return source exceeds the required contract".into());
        }
        Ok(())
    }

    // Infer only the interface's local variables. The regular resolver below
    // still checks the enclosing constructor, reference kind and array length.
    fn infer_local(
        &mut self,
        pattern: &TempType,
        actual: TypeIndex,
        locals: &HashSet<&str>,
        s: &mut dyn Resolution,
    ) -> Checked<()> {
        if actual.is_empty() {
            return Err("cannot infer a local type from void".into());
        }
        if let Some(name) = bare(pattern)
            && locals.contains(name)
        {
            if let Some(bound) = self.types.get(name)
                && !bound.same_argument(actual, s)
            {
                return Err(format!("inconsistent inferred type for `{name}`"));
            }
            self.types.insert(name.to_owned(), actual);
            return Ok(());
        }
        match (plain(pattern), s.get_type(actual).unqualified(s)) {
            (TempType::Reference { inner, .. }, CompileType::Ref(reference)) => {
                let pointed = reference.clone().deref(s).ok_or("expected reference")?;
                self.infer_local(&inner.0, pointed, locals, s)?;
            }
            (TempType::Array { element, .. }, CompileType::List(list)) => {
                let item = list.element_type;
                self.infer_local(&element.0, item, locals, s)?;
            }
            (TempType::Generic { args, .. }, CompileType::Unit(unit)) => {
                if let Some(app) = &unit.application {
                    for ((ty, _), item) in args.iter().zip(app.arguments.clone()) {
                        self.infer_local(ty, item, locals, s)?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn check_type(
        &mut self,
        c: &mut Config,
        s: &mut dyn Resolution,
        raw: &Spanned<TempType>,
        actual: Option<TypeIndex>,
        locals: &HashSet<&str>,
        input: bool,
    ) -> Checked<()> {
        if !locals.is_empty()
            && let Some(actual) = actual
        {
            self.infer_local(&raw.0, actual, locals, s)?;
        }
        if let Some((path, args)) = path_type(plain(&raw.0))
            && !bare(&raw.0).is_some_and(|n| self.types.contains_key(n))
            && (constraints::find(c, path, s).is_some()
                || constraints::predicate(c, path, s).is_some())
        {
            return self
                .call(
                    c,
                    s,
                    path,
                    args,
                    Some(actual.ok_or("expected non-void result")?),
                    raw.1,
                )
                .map(|_| ());
        }
        let expected = self.resolve(c, s, raw)?;
        let Some(actual) = actual else {
            return if expected.is_empty() {
                Ok(())
            } else {
                Err("unexpected void".into())
            };
        };
        if expected.is_empty() {
            return Err("expected void".into());
        }
        let fits = if expected.contains_function_pointer(s) {
            if input {
                actual.type_check(false, &expected, s)
            } else {
                expected.type_check(false, &actual, s)
            }
        } else {
            expected.same_argument(actual, s)
        };
        if !fits {
            return Err(format!(
                "expected `{}`, found `{}`",
                expected.format(s),
                actual.format(s)
            ));
        }
        Ok(())
    }
}

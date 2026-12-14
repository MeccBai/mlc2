use super::*;

#[derive(Clone, Default)]
pub(super) struct Value {
    pub(super) paths: Vec<Path>,
    pub(super) ids: Origins,
    reservation: bool,
    pub(super) fresh: bool,
}
struct Eval<'a> {
    symbols: &'a dyn TypeLookup,
    state: &'a mut State,
    trace: &'a mut Trace,
    node: Node,
    temps: HashMap<usize, Value>,
}
impl Eval<'_> {
    fn locations(&self, paths: Vec<Path>) -> Value {
        let ids = paths
            .iter()
            .flat_map(|p| self.state.load(&p.place))
            .collect();
        Value {
            paths,
            ids,
            reservation: false,
            fresh: false,
        }
    }
    fn value(&self, r: &ExprResult) -> Value {
        match r {
            ExprResult::Variable { id, .. } | ExprResult::Global { id, .. } => {
                let mut p = Place::local(id);
                p.global = matches!(r, ExprResult::Global { .. });
                self.locations(vec![Path::direct(p)])
            }
            ExprResult::TypedPlace(t) | ExprResult::TypedValue(t) => self.temps[&t.id.0].clone(),
            ExprResult::Value(t) | ExprResult::Place(t) => self.temps[&t.0].clone(),
            ExprResult::Const { .. }
            | ExprResult::ConstantData { .. }
            | ExprResult::WideInt { .. } => Value::default(),
        }
    }
    fn demand(&mut self, ids: &Origins, span: Span) -> Result<(), SafetyError> {
        if ids.is_empty() {
            return Ok(());
        }
        // A receiver can itself store references. Keep those loans live up to
        // this use without confusing them with the receiver's storage address.
        let mut needed = ids.clone();
        let mut pending: Vec<_> = ids.iter().copied().collect();
        while let Some(id) = pending.pop() {
            for child in self.state.load(&self.trace.loans[id].place) {
                if needed.insert(child) {
                    pending.push(child);
                }
            }
        }
        if !needed.is_disjoint(&self.state.expired) {
            return Err(SafetyError {
                kind: SafetyErrorKind::ExpiredBorrow,
                span,
            });
        }
        self.node.effects.push(Effect::Use(needed));
        Ok(())
    }
    fn consume(&mut self, r: &ExprResult, write: bool, span: Span) -> Result<Value, SafetyError> {
        let mut v = self.value(r);
        let span = operand_span(r).unwrap_or(span);
        for path in v.paths.drain(..) {
            if path.place.projections.is_empty() {
                self.state.tasks.ensure_free(&path.place.root, span)?;
            }
            // A by-value copy reads the representation without an atomic load.
            let exclusive = write || contracts::copies_atomic(r, self.symbols);
            self.node.effects.push(Effect::Access(path, exclusive, span))
        }
        self.demand(&v.ids, span)?;
        Ok(v)
    }
    fn call_arguments(
        &mut self,
        sources: Option<&[usize]>,
        args: &[ExprResult],
        span: Span,
    ) -> Result<Value, SafetyError> {
        // Arguments are already evaluated. Activate fresh mutable borrows together
        // before the call accesses them. Stored references remain exclusive.
        let start = self.node.effects.len();
        let mut activate = Origins::new();
        let mut result = Value::default();
        for (index, arg) in args.iter().enumerate() {
            let value = self.consume(arg, false, span)?;
            if value.reservation {
                activate.extend(&value.ids);
            }
            for &id in &value.ids {
                let loan = &self.trace.loans[id];
                self.node.effects.push(Effect::Access(
                    Path {
                        place: loan.place.clone(),
                        via: Some(id),
                    },
                    loan.mutable,
                    operand_span(arg).unwrap_or(span),
                ));
            }
            // All arguments participate in access checks, only selected loans escape.
            if sources.is_none_or(|indices| indices.contains(&index)) {
                result.ids.extend(value.ids);
            }
        }
        if !activate.is_empty() {
            self.node
                .effects
                .insert(start, Effect::Activate(activate, span));
        }
        Ok(result)
    }
    fn through(&mut self, v: Value, index: Element, span: Span) -> Result<Value, SafetyError> {
        for path in &v.paths {
            self.node
                .effects
                .push(Effect::Access(path.clone(), false, span));
        }
        self.demand(&v.ids, span)?;
        let paths = if v.ids.is_empty() {
            v.paths
                .into_iter()
                .map(|mut p| {
                    p.place.projections.push(Projection::Indirect(index));
                    p
                })
                .collect()
        } else {
            v.ids
                .iter()
                .map(|&id| {
                    let mut place = self.trace.loans[id].place.clone();
                    if index != Element::Fixed(0) {
                        if let Some(Projection::Index(i) | Projection::Indirect(i)) =
                            place.projections.last_mut()
                        {
                            *i = Element::Unknown;
                        }
                    }
                    Path {
                        place,
                        via: Some(id),
                    }
                })
                .collect()
        };
        Ok(self.locations(paths))
    }
    fn project(&self, mut v: Value, projection: Projection) -> Value {
        if v.paths.is_empty() {
            return v;
        }
        for p in &mut v.paths {
            p.place.projections.push(projection);
        }
        self.locations(v.paths)
    }
    fn borrow(&mut self, site: TempId, v: Value, mutable: bool, span: Span) -> Value {
        if v.paths.is_empty() {
            return v;
        }
        let mut ids = Origins::new();
        for mut path in v.paths {
            let loans = &mut self.trace.loans;
            let mut parents = Origins::new();
            if let Some(i) = path.via {
                parents.extend(&loans[i].parents);
                parents.insert(i);
            }
            // A loop can follow a recursive field forever. Widen a repeated
            // projection at this site to its first borrowed prefix.
            for &ancestor in &parents {
                let prior = &loans[ancestor];
                if prior.site == Some(site)
                    && prior.place.same_root(&path.place)
                    && path.place.projections.starts_with(&prior.place.projections)
                {
                    path.place = prior.place.clone();
                    break;
                }
            }
            let candidates = self.trace.sites.entry(site.0).or_default();
            let id = if let Some(&i) = candidates.iter().find(|&&i| loans[i].place == path.place) {
                parents.remove(&i);
                loans[i].parents.extend(parents);
                i
            } else {
                candidates.push(loans.len());
                loans.push(Loan {
                    site: Some(site),
                    place: path.place,
                    mutable,
                    parents,
                });
                loans.len() - 1
            };
            ids.insert(id);
        }
        self.node.effects.push(Effect::Borrow(ids.clone(), span));
        Value {
            ids,
            paths: vec![],
            reservation: mutable,
            fresh: false,
        }
    }
}

pub fn carries(ty: TypeIndex, s: &dyn TypeLookup) -> bool {
    if ty.is_empty() {
        return false;
    }
    match s.get_type(ty).unqualified() {
        CompileType::Ref(_) => !ty.is_resource(s),
        CompileType::Str => true,
        CompileType::Unit(u) => u.variant.as_ref().map_or_else(
            || u.members.iter().any(|m| carries(m.member_type, s)),
            |union| union.candidates.iter().any(|ty| carries(*ty, s)),
        ),
        CompileType::List(l) => carries(l.element_type, s),
        _ => false,
    }
}
impl Analysis<'_> {
    pub(super) fn eval(
        &self,
        e: Expr,
        state: &mut State,
        place: bool,
    ) -> Result<Option<Value>, SafetyError> {
        use ExprInst::*;
        let body = self.body;
        let fallback = body.span(e);
        let prev = std::mem::replace(
            &mut state.tails,
            vec![Edge {
                from: e,
                possible: None,
            }],
        );
        let mut trace = self.trace.borrow_mut();
        let mut ev = Eval {
            symbols: self.symbols,
            trace: &mut trace,
            state,
            node: Node {
                prev,
                ..Node::default()
            },
            temps: HashMap::new(),
        };
        let mut skip = 0;
        let mut fresh = 0;
        let mut conditional = false;
        for (offset, inst) in body.range(e).zip(body.instructions(e)) {
            if offset < skip {
                continue;
            }
            let creates = contracts::creates(inst, self.symbols);
            let (dst, mut v) = match inst {
                RefOf { dst, place, span }
                | MutRefOf { dst, place, span }
                | SubRef {
                    dst, place, span, ..
                } => {
                    let mutable = matches!(inst, MutRefOf { .. } | SubRef { mutable: true, .. });
                    (dst.id, ev.borrow(dst.id, ev.value(place), mutable, *span))
                }
                RefCopy {
                    dst,
                    source,
                    mutable,
                    span,
                } => {
                    let v = ev.value(source);
                    let v = if v.ids.is_empty() {
                        ev.through(v, Element::Unknown, *span)?
                    } else {
                        ev.through(v, Element::Fixed(0), *span)?
                    };
                    (dst.id, ev.borrow(dst.id, v, *mutable, *span))
                }
                Move { dst, source, span } => (dst.id, ev.consume(source, true, *span)?),
                Prepare { dst, source, .. } | Read { dst, source } | Copy { dst, source } => {
                    (*dst, ev.consume(source, false, fallback)?)
                }
                IndexBase { dst, source, .. } => (*dst, ev.value(source)),
                IndexAddress {
                    dst,
                    pointer,
                    index,
                    through_ref,
                    constant_index: fixed,
                    span,
                    ..
                } => {
                    ev.consume(index, false, *span)?;
                    let elem = fixed
                        .or_else(|| constant_index(index))
                        .map_or(Element::Unknown, Element::Fixed);
                    let v = ev.temps[&pointer.0].clone();
                    (
                        dst.id,
                        if *through_ref {
                            ev.through(v, elem, *span)?
                        } else {
                            ev.project(v, Projection::Index(elem))
                        },
                    )
                }
                MemberAddress {
                    dst,
                    base,
                    field,
                    through_ref,
                    span,
                    ..
                } => {
                    let mut v = ev.value(base);
                    if *through_ref {
                        v = ev.through(v, Element::Fixed(0), *span)?
                    }
                    (dst.id, ev.project(v, Projection::Field(*field)))
                }
                DerefAddress { dst, source, span } => (
                    dst.id,
                    ev.through(ev.value(source), Element::Fixed(0), *span)?,
                ),
                Unary {
                    dst, input, span, ..
                } => {
                    ev.consume(input, false, *span)?;
                    (dst.id, Value::default())
                }
                EnumPayload { dst, source } => {
                    ev.consume(source, false, fallback)?;
                    (dst.id, Value::default())
                }
                Binary {
                    dst, left, right, ..
                } => {
                    ev.consume(left, false, fallback)?;
                    ev.consume(right, false, fallback)?;
                    (*dst, Value::default())
                }
                CheckNonZero { divisor, span } => {
                    ev.consume(divisor, false, *span)?;
                    continue;
                }
                InitializeUnion {
                    dst, payload, span, ..
                } => (*dst, ev.consume(payload, false, *span)?),
                Initialize {
                    dst, values, span, ..
                } => {
                    let mut v = Value::default();
                    for arg in values {
                        v.ids.extend(ev.consume(arg, false, *span)?.ids);
                    }
                    (*dst, v)
                }
                Call {
                    dst,
                    args,
                    result_type,
                    span,
                    ..
                }
                | Intrinsic {
                    dst,
                    args,
                    result_type,
                    span,
                    ..
                } => {
                    if let Call {
                        callee: Callee::Indirect { pointer, .. },
                        ..
                    } = inst
                    {
                        ev.consume(pointer, false, *span)?;
                    }
                    let sources = match inst {
                        Call { callee, .. } if !creates => self.symbols.return_sources(callee),
                        _ => None,
                    };
                    let mut v = ev.call_arguments(sources, args, *span)?;
                    if creates {
                        // A stored mutable reference must not remain usable through
                        // its original name while the worker owns a reborrow.
                        let mut captured = Origins::new();
                        for id in v.ids {
                            let loan = &ev.trace.loans[id];
                            if loan.mutable {
                                let path = Path {
                                    place: loan.place.clone(),
                                    via: Some(id),
                                };
                                captured.extend(
                                    ev.borrow(
                                        *dst,
                                        Value {
                                            paths: vec![path],
                                            ..Value::default()
                                        },
                                        true,
                                        *span,
                                    )
                                    .ids,
                                );
                            } else {
                                captured.insert(id);
                            }
                        }
                        v.ids = captured;
                    }
                    if matches!(
                        inst,
                        Intrinsic {
                            op: crate::Intrinsic::Abort | crate::Intrinsic::Panic,
                            ..
                        }
                    ) {
                        ev.trace.nodes.insert(e, ev.node);
                        return Ok(None);
                    }
                    if let Call { callee, .. } = inst
                        && self.symbols.unlocks(callee)
                    {
                        if conditional {
                            return Err(SafetyError {
                                kind: SafetyErrorKind::InvalidUnlock,
                                span: *span,
                            });
                        }
                        let receiver = ev.value(&args[0]).ids;
                        let owner = ev.state.tasks.unlock(&receiver, ev.trace, *span)?;
                        let held = ev.state.load(&owner);
                        ev.demand(&held, *span)?;
                        ev.state.store(owner, &Origins::new(), true);
                        if result_type.is_some_and(|ty| carries(ty, self.symbols)) {
                            v.ids.retain(|id| !receiver.contains(id));
                            v.ids.extend(held);
                        }
                    }
                    if !creates
                        && !v.ids.is_empty()
                        && !result_type.is_some_and(|ty| carries(ty, self.symbols))
                    {
                        v.ids.clear()
                    }
                    (*dst, v)
                }
                FunctionAddress { dst, .. } => (*dst, Value::default()),
                ShortCircuit {
                    condition,
                    when,
                    target,
                } => {
                    ev.consume(condition, false, fallback)?;
                    conditional = true;
                    if boolean(condition) == Some(*when) {
                        skip = *target
                    }
                    continue;
                }
                Todo { .. } => {
                    ev.trace.nodes.insert(e, ev.node);
                    return Ok(None);
                }
            };
            // A projection may select a scalar from a value carrying other references.
            if !v.ids.is_empty()
                && let MemberAddress { dst, .. }
                | IndexAddress { dst, .. }
                | DerefAddress { dst, .. } = inst
                && !carries(dst.ty, self.symbols)
            {
                v.ids.clear();
            }
            if ev.trace.summarizing
                && let MemberAddress { dst, .. }
                | IndexAddress { dst, .. }
                | DerefAddress { dst, .. } = inst
                && carries(dst.ty, self.symbols)
            {
                v.ids.extend(v.paths.iter().filter_map(|p| p.via));
            }
            if creates {
                v.fresh = true;
                fresh += 1;
            }
            ev.temps.insert(dst.0, v);
        }
        let r = body.result(e);
        let v = if place {
            ev.value(r)
        } else {
            ev.consume(r, false, fallback)?
        };
        if fresh != usize::from(v.fresh) {
            return Err(SafetyError {
                kind: SafetyErrorKind::UnboundTask,
                span: fallback,
            });
        }
        ev.node.result = v.ids.clone();
        ev.trace.nodes.insert(e, ev.node);
        Ok(Some(v))
    }
}

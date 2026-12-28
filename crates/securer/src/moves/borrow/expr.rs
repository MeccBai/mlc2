use super::*;
use mlc_semantic::ast::linear::Init;

#[derive(Clone, Default)]
pub(super) struct Value {
    pub(super) paths: Vec<Path>,
    // Loans crossed while addressing a place. Only a new borrow of the
    // place depends on these loans. Reading a stored reference forwards it.
    through_loans: Origins,
    source_holder: Option<Box<Place>>,
    pub(super) ids: Origins,
    pub(super) holders: Relation,
    pub(super) fields: BTreeMap<Vec<SourceStep>, Origins>,
    owned_address: bool,
    reservation: bool,
    pub(super) fresh: bool,
}
impl Value {
    fn read_source(&mut self) -> Option<Relation> {
        // Only an ELIR temporary has no address. An empty slot relation
        // never turns a place read into an unqualified direct demand.
        (!self.paths.is_empty()).then(|| std::mem::take(&mut self.holders))
    }
}
struct Eval<'a> {
    enclosing: Option<Expr>,
    symbols: &'a dyn mlc_semantic::ast::linear::CallLookup,
    state: &'a mut State,
    trace: &'a mut Trace,
    node: Node,
    temps: HashMap<usize, Value>,
}
impl Eval<'_> {
    fn locations(&mut self, paths: Vec<Path>) -> Value {
        let mut result = Value::default();
        for path in &paths {
            self.state
                .read_into(&path.place, &mut result, self.trace, self.symbols);
        }
        result.paths = paths;
        result
    }
    fn value(&mut self, r: &ExprResult) -> Value {
        match r {
            ExprResult::Variable { id, .. } => {
                self.locations(vec![Path::direct(self.trace.local(id))])
            }
            ExprResult::Global { id, .. } => {
                let mut p = Place::local(id);
                p.global = true;
                self.locations(vec![Path::direct(p)])
            }
            ExprResult::TypedPlace(t) | ExprResult::TypedValue(t) => self.temps[&t.id.0].clone(),
            ExprResult::Value(t) | ExprResult::Place(t) => self.temps[&t.0].clone(),
            ExprResult::Const { .. }
            | ExprResult::ConstantData { .. }
            | ExprResult::WideInt { .. } => Value::default(),
        }
    }
    fn remember_holder(&self, value: &mut Value) {
        if let [path] = &value.paths[..]
            && (value.ids.len() > 1
                || value
                    .ids
                    .iter()
                    .any(|&id| matches!(self.trace.loans[id].generation, Generation::Earlier(_))))
            && let [(holder, ids)] = value.holders.0.as_slice()
            && *holder == path.place
            && *ids == value.ids
            && path.place.restored_by(&path.place)
        {
            value.source_holder = Some(Box::new(path.place.clone()));
        }
    }
    fn demand(
        &mut self,
        ids: &Origins,
        holders: Option<Relation>,
        span: Span,
    ) -> Result<(), SafetyError> {
        if ids.is_empty() {
            return Ok(());
        }
        // A receiver can itself store references. Keep those loans live up to
        // this use without confusing them with the receiver's storage address.
        let mut needed = ids.clone();
        // Place reads capture the actual slots before projection or mutation.
        // ELIR temporaries are resolved by their earlier operand/borrow events.
        let mut read = match holders {
            Some(held) => Demand {
                held,
                direct: Origins::new(),
            },
            None => Demand {
                held: Relation::default(),
                direct: ids.clone(),
            },
        };
        let mut pending: Vec<_> = ids.iter().copied().collect();
        while let Some(id) = pending.pop() {
            for (holder, children) in &self.state.slots {
                if !holder.overlaps(&self.trace.loans[id].place) {
                    continue;
                }
                read.held.add(holder, children);
                for &child in children {
                    if needed.insert(child) {
                        pending.push(child);
                    }
                }
            }
        }
        if !needed.is_disjoint(&self.state.expired) {
            return Err(SafetyError {
                kind: SafetyErrorKind::ExpiredBorrow,
                span,
            });
        }
        self.node.effects.push(Effect::Use(read));
        Ok(())
    }
    fn consume(&mut self, r: &ExprResult, write: bool, span: Span) -> Result<Value, SafetyError> {
        let mut v = self.value(r);
        let span = operand_span(r).unwrap_or(span);
        self.remember_holder(&mut v);
        let source = v.read_source();
        if !v.paths.is_empty() {
            for path in &v.paths {
                if path.place.projections.is_empty() {
                    self.state.tasks.ensure_free(&path.place.root, span)?;
                }
            }
            let exclusive = write || contracts::copies_atomic(r, self.symbols);
            self.node.effects.push(Effect::Access(
                std::mem::take(&mut v.paths),
                exclusive,
                span,
            ));
        }
        self.demand(&v.ids, source, span)?;
        v.through_loans.clear();
        Ok(v)
    }
    fn call_arguments(
        &mut self,
        sources: Option<&[ReturnSource]>,
        dst: TempId,
        result_type: Option<TypeIndex>,
        args: &[ExprResult],
        span: Span,
    ) -> Result<Value, SafetyError> {
        // Arguments are already evaluated. Activate fresh mutable borrows together
        // before the call accesses them. Stored references remain exclusive.
        let start = self.node.effects.len();
        let mut activate = Origins::new();
        let mut arguments = Vec::new();
        // While checking a body, keep nested result loans in distinct
        // storage so a forwarded inner reference cannot become an outer one.
        let depth = if self.trace.checking_contract && sources.is_some() {
            result_type.map_or(0, |t| signature::stored_depth(t, self.symbols))
        } else {
            0
        };
        let mut nested = vec![Origins::new(); depth];
        let mut result = Value::default();
        for (index, arg) in args.iter().enumerate() {
            let value = self.consume(arg, false, span)?;
            if value.reservation {
                activate.extend(&value.ids);
            }
            if !value.ids.is_empty() {
                let mut stored = Origins::new();
                // A receiver can also access references stored inside it.
                for &id in &value.ids {
                    let loan = &self.trace.loans[id];
                    if loan.mutable {
                        stored.extend(self.state.load(&loan.place));
                    }
                }
                arguments.push(Argument {
                    loans: value.ids.clone(),
                    stored,
                    holder: value.source_holder,
                    span: operand_span(arg).unwrap_or(span),
                });
            }
            // All arguments participate in access checks, only selected loans escape.
            let Some(sources) = sources else {
                result.ids.extend(&value.ids);
                continue;
            };
            for source in sources {
                let chain;
                let ids = match source.origin {
                    ReturnOrigin::Direct(i) if i == index => &value.ids,
                    ReturnOrigin::Stored(i, depth) if i == index => {
                        let mut current = value.ids.clone();
                        for _ in 0..depth {
                            let mut stored = Value::default();
                            for &id in &current {
                                let place = self.trace.loans[id].place.clone();
                                if !self.state.read_into(
                                    &place,
                                    &mut stored,
                                    self.trace,
                                    self.symbols,
                                ) {
                                    stored.ids.insert(id);
                                }
                            }
                            current = stored.ids;
                        }
                        chain = current;
                        &chain
                    }
                    _ => continue,
                };
                if source.output_depth > 0 && !nested.is_empty() {
                    nested[source.output_depth - 1].extend(ids);
                } else {
                    result.ids.extend(ids);
                }
            }
        }
        if !arguments.is_empty() {
            self.node.effects.push(Effect::Call(arguments));
        }
        if let Some(deepest) = nested.pop() {
            nested.insert(0, std::mem::replace(&mut result.ids, deepest));
        }
        for (level, ids) in nested.into_iter().enumerate().rev() {
            let place = Place::local(&VariableId {
                name: format!("#return{}:{level}", dst.0),
                ty: result_type.unwrap(),
                declaration: span,
                constant: false,
            });
            self.state.store(place.clone(), &result.ids, true);
            if !result.ids.is_empty() {
                self.node.effects.push(Effect::Store(place.clone()));
            }
            let paths = if ids.is_empty() {
                vec![Path::direct(place)]
            } else {
                ids.into_iter()
                    .map(|id| Path {
                        place: place.clone(),
                        via: Some(id),
                        holder: None,
                    })
                    .collect()
            };
            result = self.borrow(
                dst,
                Value {
                    paths,
                    ..Value::default()
                },
                false,
                span,
            );
        }
        if !activate.is_empty() {
            self.node
                .effects
                .insert(start, Effect::Activate(activate, span));
        }
        Ok(result)
    }
    fn through(&mut self, mut v: Value, index: Element, span: Span) -> Result<Value, SafetyError> {
        if !v.paths.is_empty() {
            self.node
                .effects
                .push(Effect::Access(v.paths.clone(), false, span));
        }
        self.remember_holder(&mut v);
        let source = v.read_source();
        self.demand(&v.ids, source, span)?;
        let mut through_loans = v.through_loans;
        // Loans inside an owned allocation describe its elements, not its address.
        let paths = if v.owned_address || v.ids.is_empty() {
            v.paths
                .into_iter()
                .map(|mut p| {
                    p.place.projections.push(Projection::Indirect(index));
                    p
                })
                .collect()
        } else {
            // Following a stored pointer replaces the current addressing paths.
            // Preserve how we reached the pointer for a later explicit reborrow.
            through_loans.extend(v.paths.iter().filter_map(|path| path.via));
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
                        holder: v.source_holder.clone(),
                    }
                })
                .collect()
        };
        let mut result = self.locations(paths);
        result.through_loans = through_loans;
        Ok(result)
    }
    fn project(&mut self, mut v: Value, projection: Projection) -> Value {
        if v.paths.is_empty() {
            return v;
        }
        for p in &mut v.paths {
            p.place.projections.push(projection);
        }
        let mut result = self.locations(v.paths);
        result.through_loans = v.through_loans;
        result
    }
    fn borrow(&mut self, site: TempId, v: Value, mutable: bool, span: Span) -> Value {
        if v.paths.is_empty() {
            return v;
        }
        let mut ids = Origins::new();
        for path in v.paths {
            let id = self.trace.intern(site, path, mutable, self.enclosing);
            ids.insert(id);
        }
        self.node.effects.push(Effect::Borrow(ids.clone(), span));
        Value {
            ids,
            reservation: mutable,
            ..Value::default()
        }
    }
}

impl Trace {
    pub(super) fn intern(
        &mut self,
        site: TempId,
        mut path: Path,
        mutable: bool,
        enclosing: Option<Expr>,
    ) -> usize {
        let loans = &mut self.loans;
        let mut may_parents = Origins::new();
        let mut must_parents = Origins::new();
        if let Some(i) = path.via {
            may_parents.clone_from(&loans[i].may_parents);
            must_parents.clone_from(&loans[i].must_parents);
            may_parents.insert(i);
            must_parents.insert(i);
        }
        // A loop can follow a recursive field forever. Widen a repeated
        // projection at this site to its first borrowed prefix.
        for &ancestor in &may_parents {
            let prior = &loans[ancestor];
            if prior.site == Some(site)
                && prior.place.same_root(&path.place)
                && path.place.projections.starts_with(&prior.place.projections)
            {
                path.place = prior.place.clone();
                break;
            }
        }
        let candidates = self.sites.entry(site.0).or_default();
        let id = if let Some(&i) = candidates.iter().find(|&&i| loans[i].place == path.place) {
            may_parents.remove(&i);
            if loans[i].must_parent_holder != path.holder {
                loans[i].must_parent_holder = None;
            }
            if loans[i].merge_parents(may_parents, &must_parents) {
                self.parent_revision += 1;
            }
            i
        } else {
            candidates.push(loans.len());
            loans.push(Loan {
                generation: Generation::Current,
                site: Some(site),
                place: path.place,
                mutable,
                may_parents,
                must_parents,
                must_parent_holder: path.holder,
            });
            loans.len() - 1
        };
        if let Some(condition) = enclosing {
            self.generations.register(condition, id);
        }
        id
    }
}

/// Aggregates and owned pointers introduce storage. A plain pointer
/// returned by a call keeps its existing provenance.
fn temporary_owner(
    inst: &ExprInst,
    symbols: &dyn mlc_semantic::ast::linear::CallLookup,
) -> Option<(TypeIndex, Span)> {
    use mlc_elir::ExprInst::*;
    let (ty, span) = match inst {
        Call {
            result_type: Some(ty),
            span,
            ..
        }
        | Intrinsic {
            result_type: Some(ty),
            span,
            ..
        }
        | Initialize {
            init: Init::Aggregate { owner: ty, .. },
            span,
            ..
        }
        | InitializeUnion {
            owner: ty, span, ..
        } if !ty.is_empty() => (*ty, *span),
        _ => return None,
    };
    match symbols.get_type(ty).unqualified(symbols) {
        CompileType::Unit(_) | CompileType::List(_) => Some((ty, span)),
        CompileType::Ref(r) if r.ownership => Some((ty, span)),
        _ => None,
    }
}

pub use mlc_semantic::ast::contract::carries;
impl Analysis<'_> {
    pub(super) fn eval(
        &self,
        e: Expr,
        state: &mut State,
        place: bool,
    ) -> Result<Option<Value>, SafetyError> {
        use mlc_elir::ExprInst::*;
        let body = self.body;
        let fallback = body.span(e);
        let prev = std::mem::replace(
            &mut state.tails,
            vec![Edge {
                back: None,
                from: e,
                possible: None,
            }],
        );
        let mut trace = self.trace.borrow_mut();
        let mut ev = Eval {
            enclosing: self.enclosing,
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
        let mut owners = Vec::new();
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
                    let mut addressed = ev.value(place);
                    let through_loans = std::mem::take(&mut addressed.through_loans);
                    let mut borrowed = ev.borrow(dst.id, addressed, mutable, *span);
                    // Accessing a stored reference needs the container during the
                    // read, but only the pointee is a source of the returned loan.
                    if !ev.trace.checking_contract {
                        borrowed.ids.extend(through_loans);
                    }
                    (dst.id, borrowed)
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
                DerefAddress { dst, source, span } => {
                    let value = ev.value(source);
                    (dst.id, ev.through(value, Element::Fixed(0), *span)?)
                }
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

                InitializeUnion {
                    dst, payload, span, ..
                } => {
                    let mut v = ev.consume(payload, false, *span)?;
                    v.fields.clear();
                    (*dst, v)
                }
                Initialize {
                    dst,
                    values,
                    span,
                    init,
                } => {
                    let mut v = Value::default();
                    for (index, arg) in values.iter().enumerate() {
                        let field = ev.consume(arg, false, *span)?;
                        match init {
                            Init::Aggregate {
                                structure: true, ..
                            } => v.member(SourceStep::Field(index), &field),
                            Init::Aggregate {
                                structure: false, ..
                            } => v.member(SourceStep::Index(Some(index)), &field),
                            Init::String { .. } => v.ids.extend(field.ids),
                        }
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
                    let signature = match inst {
                        Call { callee, .. } => self.symbols.signature(callee),
                        _ => None,
                    };
                    let sources = signature
                        .as_ref()
                        .filter(|sig| !creates && !sig.contract.implicit())
                        .map(|sig| {
                            signature::routes(
                                sig.contract,
                                sig.params.iter().map(|p| p.0),
                                sig.result,
                                self.symbols,
                            )
                        });
                    let mut v =
                        ev.call_arguments(sources.as_deref(), *dst, *result_type, args, *span)?;
                    if let Some(sig) = signature
                        && !sig.contract.writes.is_empty()
                    {
                        let mut pending = Vec::new();
                        for &(from, to) in &sig.contract.writes {
                            let ids = ev.value(&args[from]).ids;
                            if ids.is_empty() && !carries(sig.params[from].0, self.symbols) {
                                continue;
                            }
                            for id in ev.value(&args[to]).ids {
                                let dest = &ev.trace.loans[id].place;
                                self.validate_write(ev.trace, dest, &ids, *span)?;
                                pending.push((dest.clone(), ids.clone()));
                            }
                        }
                        // All sources are read before any target changes.
                        for (dest, ids) in pending {
                            ev.state.store(dest, &ids, false);
                        }
                    }
                    let returned_ref = result_type.filter(|ty| !ty.is_empty()).and_then(|ty| {
                        match self.symbols.get_type(ty).unqualified(self.symbols) {
                            CompileType::Ref(r) if !r.ownership => Some(r.mut_base),
                            _ => None,
                        }
                    });
                    if creates || (matches!(inst, Call { .. }) && returned_ref.is_some()) {
                        // Each transfer of an exclusive input has its own lifetime.
                        // Reusing the parent's id would make sibling calls aliases.
                        let mut captured = Origins::new();
                        for id in v.ids {
                            let loan = &ev.trace.loans[id];
                            if loan.mutable {
                                let path = Path {
                                    place: loan.place.clone(),
                                    via: Some(id),
                                    holder: None,
                                };
                                captured.extend(
                                    ev.borrow(
                                        *dst,
                                        Value {
                                            paths: vec![path],
                                            ..Value::default()
                                        },
                                        returned_ref.unwrap_or(true),
                                        *span,
                                    )
                                    .ids,
                                );
                            } else {
                                captured.insert(id);
                            }
                        }
                        v.ids = captured;
                        v.fields.clear();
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
                        let stored = ev.locations(vec![Path::direct(owner.clone())]);
                        let held = stored.ids;
                        ev.demand(&held, Some(stored.holders), *span)?;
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
                        v.ids.clear();
                        v.fields.clear();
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
            // A direct projection such as @make()[0] borrows an unnamed owner.
            // Keep its storage separate from the references stored inside it.
            if let Some((ty, declaration)) = temporary_owner(inst, self.symbols) {
                let place = Place::scoped(
                    &VariableId {
                        name: format!("#temp{}", dst.0),
                        ty,
                        declaration,
                        constant: false,
                    },
                    self.scope,
                );
                ev.state.store_value(place.clone(), &v, true);
                if !v.ids.is_empty() {
                    ev.node.effects.push(Effect::Store(place.clone()));
                }
                if !body.block_temporaries(e) {
                    owners.push(place.clone());
                }
                v.holders = Relation::default();
                for (slot, ids) in &ev.state.slots {
                    if slot.overlaps(&place) {
                        v.holders.add(slot, ids);
                    }
                }
                v.paths.push(Path::direct(place));
            }
            // A projection may select a scalar from a value carrying other references.
            if !v.ids.is_empty()
                && let MemberAddress { dst, .. }
                | IndexAddress { dst, .. }
                | DerefAddress { dst, .. } = inst
                && !carries(dst.ty, self.symbols)
            {
                v.ids.clear();
                v.fields.clear();
            }
            if ev.trace.checking_contract
                && v.ids.is_empty()
                && let MemberAddress { dst, .. }
                | IndexAddress { dst, .. }
                | DerefAddress { dst, .. } = inst
                && carries(dst.ty, self.symbols)
            {
                v.ids.extend(v.paths.iter().filter_map(|p| p.via));
            }
            if let MemberAddress { dst, .. } | IndexAddress { dst, .. } | DerefAddress { dst, .. } =
                inst
            {
                v.owned_address = dst.ty.is_resource(self.symbols);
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
        for owner in owners {
            ev.state.store(owner.clone(), &Origins::new(), true);
            ev.state.expired.extend(
                v.ids
                    .iter()
                    .copied()
                    .filter(|&id| ev.trace.loans[id].place.same_root(&owner)),
            );
        }
        ev.trace.nodes.insert(e, ev.node);
        Ok(Some(v))
    }
}

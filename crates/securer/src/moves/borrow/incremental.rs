//! Warm starts for inner loops of a monotone shared-scalar nest.
//! A cache lives for one analysis only, including its loan numbering.
use super::*;
use queue::{Frame, Source};

#[derive(Default)]
pub(super) struct Headers(BTreeMap<Expr, State>);

impl Headers {
    pub(super) fn resume(&mut self, condition: Expr, entry: &mut State) {
        let Some(mut warm) = self.0.remove(&condition) else {
            return;
        };
        // The classified prefix is straight-line. Its single entry edge is
        // first, followed by backedges. Its mask already holds the complete
        // previous input, so a second copy of the input is unnecessary.
        let prior = warm.tails[0].possible.as_ref().unwrap();
        assert!(
            prior.0.iter().all(|(slot, old)| entry
                .slots
                .iter()
                .find(|(p, _)| p == slot)
                .is_some_and(|(_, new)| old.is_subset(new))),
            "non-monotone inner loop entry"
        );
        // Preserve masks in predecessor coordinates. Even an unchanged
        // entry runs a full iteration to refresh effects, exits and Trace.
        warm.merge(std::mem::take(entry));
        *entry = warm;
    }

    pub(super) fn save(&mut self, condition: Expr, header: State) {
        self.0.insert(condition, header);
    }

    pub(super) fn finish_nest(&mut self) {
        self.0.clear();
    }
}

impl Analysis<'_> {
    pub(super) fn plan_nest(
        &self,
        condition: Expr,
        body: &[Stmt],
        step: Option<&Stmt>,
        entry: &State,
        trace: &mut Trace,
    ) -> Solver {
        if self.solver == Solver::Cold
            || step.is_some()
            || !entry.expired.is_empty()
            || entry.tasks.size() != 0
            || !body.iter().any(|s| matches!(s, Stmt::While { .. }))
        {
            return Solver::Cold;
        }
        let mut nest = Nest {
            analysis: self,
            depths: HashMap::new(),
            entry,
            frames: Vec::new(),
        };
        if !nest.accepts(condition, body, 1) {
            return Solver::Cold;
        }
        if self.solver == Solver::Queue {
            trace.solve_nest(nest.frames.pop().unwrap(), entry, self.scope);
        }
        self.solver
    }
}

struct Nest<'a, 'b> {
    analysis: &'a Analysis<'b>,
    depths: HashMap<VariableId, usize>,
    entry: &'a State,
    frames: Vec<Frame>,
}

impl Nest<'_, '_> {
    fn accepts(&mut self, condition: Expr, body: &[Stmt], depth: usize) -> bool {
        if self.analysis.solver == Solver::Queue {
            self.frames.push(Frame::new(condition));
        }
        let ir = self.analysis.body;
        boolean(ir.result(condition)).is_none()
            && self.scalar(condition)
            && body.iter().all(|s| match s {
                Stmt::SourcePosition(_) => true,
                Stmt::While { condition, body } => {
                    if !self.accepts(*condition, body, depth + 1) {
                        return false;
                    }
                    if self.analysis.solver == Solver::Queue {
                        let child = self.frames.pop().unwrap();
                        self.frames.last_mut().unwrap().nest(child);
                    }
                    true
                }
                Stmt::Declare {
                    binding,
                    initializer,
                } => {
                    self.depths.insert(binding.clone(), depth);
                    self.write(binding, *initializer)
                }
                Stmt::Assign { left, right, .. } if ir.instructions(*left).is_empty() => {
                    matches!(ir.result(*left), ExprResult::Variable{id,..} if self.write(id,*right))
                }
                _ => false,
            })
    }

    fn base(&self, ty: TypeIndex) -> bool {
        let symbols = self.analysis.symbols;
        matches!(
            symbols.get_type(ty).unqualified(symbols),
            CompileType::Base(_)
        )
    }

    fn shared(&self, ty: TypeIndex) -> bool {
        let symbols = self.analysis.symbols;
        matches!(symbols.get_type(ty).unqualified(symbols),CompileType::Ref(r)
            if !r.ownership && !r.mut_base && r.level==1 && self.base(r.base))
    }

    // A fixed root or copied slot may only flow into its own or a
    // shorter scope. Exiting a scope then only removes local rows.
    fn write(&mut self, dest: &VariableId, expr: Expr) -> bool {
        if self.base(dest.ty) {
            return self.scalar(expr);
        }
        if !self.shared(dest.ty) {
            return false;
        }
        let ir = self.analysis.body;
        let depth = self.depths.get(dest).copied().unwrap_or(0);
        let (source, site) = match ir.instructions(expr) {
            [] => (ir.result(expr), None),
            [ExprInst::Read { source, .. } | ExprInst::Copy { source, .. }] => (source, None),
            [ExprInst::RefOf { place, dst, .. }] => (place, Some(dst.id)),
            _ => return false,
        };
        let ExprResult::Variable { id, .. } = source else {
            return false;
        };
        let from = self.depths.get(id).copied().unwrap_or(0);
        let valid_source = match site {
            Some(_) => self.base(id.ty),
            None => self.shared(id.ty),
        };
        if from > depth || !valid_source {
            return false;
        }
        if self.analysis.solver == Solver::Warm {
            return true;
        }
        // Opaque external addresses can have no provenance row.
        let present = |v: &VariableId| {
            self.entry
                .slots
                .iter()
                .any(|(p, _)| &p.root == v && p.projections.is_empty())
        };
        if (depth == 0 && !present(dest)) || (site.is_none() && from == 0 && !present(id)) {
            return false;
        }
        let value = match site {
            Some(site) => Source::Root(site, id.clone(), from),
            None => Source::Slot(id.clone()),
        };
        for frame in &mut self.frames[depth..] {
            frame.carry(dest);
        }
        self.frames.last_mut().unwrap().write(dest.clone(), value);
        true
    }

    fn scalar(&self, expr: Expr) -> bool {
        use mlc_elir::ExprInst::*;
        let ir = self.analysis.body;
        let plain = |v: &ExprResult| match v {
            ExprResult::Variable { id, .. } => self.base(id.ty),
            ExprResult::Global { .. } => false,
            _ => true,
        };
        plain(ir.result(expr))
            && ir.instructions(expr).iter().all(|i| match i {
                Binary { left, right, .. } => plain(left) && plain(right),
                Read { source, .. } | Copy { source, .. } | Unary { input: source, .. } => {
                    plain(source)
                }
                DerefAddress {
                    source: ExprResult::Variable { id, .. },
                    ..
                } => self.shared(id.ty),
                _ => false,
            })
    }
}

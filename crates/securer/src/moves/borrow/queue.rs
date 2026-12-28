//! One dependency graph for a whole shared-scalar nest. Copying a slot
//! copies its current node, so later overwrites cannot change an earlier read.
use super::*;

pub(super) enum Source {
    Slot(VariableId),
    Root(TempId, VariableId, usize),
}

enum Step {
    Store(VariableId, Source),
    Loop(Frame),
}

pub(super) struct Frame {
    condition: Expr,
    carried: Vec<VariableId>,
    steps: Vec<Step>,
}

impl Frame {
    pub(super) fn new(condition: Expr) -> Self {
        Self {
            condition,
            carried: Vec::new(),
            steps: Vec::new(),
        }
    }
    pub(super) fn carry(&mut self, id: &VariableId) {
        if !self.carried.contains(id) {
            self.carried.push(id.clone());
        }
    }
    pub(super) fn nest(&mut self, child: Self) {
        self.steps.push(Step::Loop(child));
    }
    pub(super) fn write(&mut self, id: VariableId, source: Source) {
        self.steps.push(Step::Store(id, source));
    }
}

#[derive(Default)]
pub(super) struct Headers(BTreeMap<Expr, Vec<(VariableId, Origins)>>);

impl Headers {
    pub(super) fn apply(&mut self, condition: Expr, entry: &mut State) {
        // Freeze the incoming mask before replacing any slot with its solution.
        entry.restrict_edges();
        for (id, origins) in self.0.remove(&condition).unwrap() {
            let (_, row) = entry
                .slots
                .iter_mut()
                .find(|(p, _)| p.root == id && p.projections.is_empty())
                .unwrap();
            *row = origins;
        }
    }
}

#[derive(Clone, Copy)]
struct NodeId(usize);

#[derive(Default)]
struct Slot {
    facts: Origins,
    users: Vec<(NodeId, Option<Expr>)>,
}

#[derive(Default)]
struct Graph {
    slots: Vec<Slot>,
    bindings: HashMap<VariableId, NodeId>,
    heads: Vec<(Expr, Vec<(VariableId, NodeId)>)>,
    pending: Vec<(NodeId, usize)>,
}

impl Graph {
    fn node(&mut self) -> NodeId {
        let id = NodeId(self.slots.len());
        self.slots.push(Slot::default());
        id
    }

    fn insert(&mut self, node: NodeId, origin: usize) {
        if self.slots[node.0].facts.insert(origin) {
            self.pending.push((node, origin));
        }
    }

    fn current(&mut self, id: &VariableId, entry: &State) -> NodeId {
        if let Some(&node) = self.bindings.get(id) {
            return node;
        }
        let node = self.node();
        let (_, origins) = entry
            .slots
            .iter()
            .find(|(p, _)| &p.root == id && p.projections.is_empty())
            .unwrap();
        for &origin in origins {
            self.insert(node, origin);
        }
        self.bindings.insert(id.clone(), node);
        node
    }

    fn connect(&mut self, frame: Frame, trace: &mut Trace, entry: &State, scope: ScopeTag) {
        let condition = frame.condition;
        let mut heads = Vec::with_capacity(frame.carried.len());
        for id in frame.carried {
            let input = self.current(&id, entry);
            let head = self.node();
            self.slots[input.0].users.push((head, None));
            self.bindings.insert(id.clone(), head);
            heads.push((id, head));
        }

        // Depth-first numbering matches the first traversal of the cold solver.
        for step in frame.steps {
            match step {
                Step::Store(dest, source) => {
                    let value = match source {
                        Source::Slot(id) => self.current(&id, entry),
                        Source::Root(site, id, depth) => {
                            let place = if depth == 0 {
                                trace.local(&id)
                            } else {
                                Place::scoped(&id, ScopeTag(scope.0 + depth as u32))
                            };
                            let loan =
                                trace.intern(site, Path::direct(place), false, Some(condition));
                            let node = self.node();
                            self.insert(node, loan);
                            node
                        }
                    };
                    self.bindings.insert(dest, value);
                }
                Step::Loop(child) => {
                    trace.generations.enter(child.condition, Some(condition));
                    self.connect(child, trace, entry, scope);
                }
            }
        }
        trace.prepare_ages(condition);
        for (id, head) in &heads {
            let back = self.bindings.insert(id.clone(), *head).unwrap();
            self.slots[back.0].users.push((*head, Some(condition)));
        }
        // Only carried variables need rows. The ordinary replay handles
        // scope exit and materializes the full masks before age translation.
        self.heads.push((condition, heads));
    }

    fn propagate(mut self, trace: &mut Trace) {
        while let Some((node, origin)) = self.pending.pop() {
            #[cfg(feature = "loop-study")]
            {
                trace.stats.facts += 1;
                trace.stats.visits += self.slots[node.0].users.len();
            }
            for i in 0..self.slots[node.0].users.len() {
                let (target, age) = self.slots[node.0].users[i];
                let fact = age.map_or(origin, |condition| {
                    trace.generations.aged(condition, origin)
                });
                self.insert(target, fact);
            }
        }
        for (condition, heads) in self.heads {
            let rows = heads
                .into_iter()
                .map(|(id, node)| (id, std::mem::take(&mut self.slots[node.0].facts)))
                .collect();
            trace.solved.0.insert(condition, rows);
        }
    }
}

impl Trace {
    pub(super) fn solve_nest(&mut self, frame: Frame, entry: &State, scope: ScopeTag) {
        let mut graph = Graph::default();
        graph.connect(frame, self, entry, scope);
        graph.propagate(self);
    }
}

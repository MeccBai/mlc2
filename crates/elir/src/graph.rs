//! Edges are read directly from checked instructions, including function addresses.
use super::*;
use std::collections::{HashMap, HashSet};
use std::ops::Deref;
pub struct CallSite<'a, M: Model> {
    pub callee: &'a Callee<M>,
    pub span: Span,
    pub result_type: Option<M::TypeIndex>,
}

impl<M: Model> LinearBody<M> {
    pub fn calls(&self) -> impl Iterator<Item = CallSite<'_, M>> {
        self.instruction_stream()
            .iter()
            .filter_map(|inst| match inst {
                ExprInst::Call {
                    callee,
                    span,
                    result_type,
                    ..
                } => Some(CallSite {
                    callee,
                    span: *span,
                    result_type: *result_type,
                }),
                _ => None,
            })
    }

    /// Taking an address keeps the function alive without executing its body.
    pub fn references(&self) -> impl Iterator<Item = M::Node> + '_ {
        self.instruction_stream()
            .iter()
            .filter_map(|inst| match inst {
                ExprInst::Call { callee, .. } => M::direct(callee),
                ExprInst::FunctionAddress { function, .. } => Some(M::function(*function)),
                _ => None,
            })
    }
}

pub trait Definition {
    type Model: Model;
    type Body: Deref<Target = LinearBody<Self::Model>>;
    fn node(&self) -> Node<Self>;
    fn body(&self) -> &Self::Body;
}
type Node<D> = <<D as Definition>::Model as Model>::Node;
pub struct CallGraph<'a, D: Definition> {
    bodies: HashMap<Node<D>, &'a D::Body>,
}
impl<D: Definition> Default for CallGraph<'_, D> {
    fn default() -> Self {
        Self {
            bodies: HashMap::new(),
        }
    }
}
impl<'a, D: Definition> CallGraph<'a, D> {
    pub fn insert(&mut self, f: &'a D) -> Node<D> {
        let node = f.node();
        self.bodies.insert(node, f.body());
        node
    }
    pub fn body(&self, node: Node<D>) -> Option<&'a D::Body> {
        self.bodies.get(&node).copied()
    }
    pub fn reachable(&self, mut roots: Vec<Node<D>>) -> HashSet<Node<D>> {
        let mut seen = HashSet::new();
        while let Some(node) = roots.pop() {
            if seen.insert(node)
                && let Some(body) = self.body(node)
            {
                roots.extend(body.references());
            }
        }
        seen
    }
}

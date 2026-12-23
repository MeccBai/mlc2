//! A may-move graph over lexical bindings. A back edge reuses the same nodes,
//! so loops never require replaying type checking or expanding their bodies.
use mlc_syntax::parser::out::Span;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    pub slot: usize,
    pub fields: Vec<String>,
}

impl Place {
    pub fn root(slot: usize) -> Self {
        Self {
            slot,
            fields: vec![],
        }
    }
    fn covers(&self, other: &Self) -> bool {
        self.slot == other.slot && other.fields.starts_with(&self.fields)
    }
}

#[derive(Default)]
pub enum Event {
    #[default]
    Join,
    Read {
        place: Place,
        consume: bool,
        span: Span,
    },
    Initialize(Place),
}

#[derive(Default)]
struct Node {
    event: Event,
    next: Vec<usize>,
}

pub struct Graph {
    nodes: Vec<Node>,
    pub tail: Option<usize>,
}

impl Default for Graph {
    fn default() -> Self {
        Self {
            nodes: vec![Node::default()],
            tail: Some(0),
        }
    }
}

impl Graph {
    pub fn emit(&mut self, event: Event) -> usize {
        let id = self.nodes.len();
        self.nodes.push(Node {
            event,
            ..Default::default()
        });
        if let Some(previous) = self.tail.replace(id) {
            self.edge(previous, id);
        }
        id
    }
    pub fn edge(&mut self, from: usize, to: usize) {
        self.nodes[from].next.push(to);
    }
    pub fn join(&mut self, exits: impl IntoIterator<Item = Option<usize>>) {
        self.tail = None;
        let join = self.emit(Event::Join);
        for from in exits.into_iter().flatten() {
            self.edge(from, join);
        }
    }

    // A field evaluation already visited its base. Narrow that read to the
    // selected field so a move out of a sibling never invalidates this access.
    pub fn project(&mut self, base_span: Span, place: &Place) {
        if let Some(id) = self.tail
            && let Event::Read {
                place: base, span, ..
            } = &self.nodes[id].event
            && *span == base_span
            && base.covers(place)
        {
            self.nodes[id].event = Event::Join;
        }
    }

    pub fn conflicts(&self) -> Vec<(Place, Span)> {
        let mut reachable = vec![false; self.nodes.len()];
        let mut work = vec![0];
        let mut moves: Vec<(&Place, Vec<usize>)> = Vec::new();
        let mut groups = HashMap::new();
        while let Some(id) = work.pop() {
            if std::mem::replace(&mut reachable[id], true) {
                continue;
            }
            let node = &self.nodes[id];
            if let Event::Read {
                place,
                consume: true,
                ..
            } = &node.event
            {
                let group = *groups.entry(place).or_insert_with(|| {
                    moves.push((place, Vec::new()));
                    moves.len() - 1
                });
                moves[group].1.push(id);
            }
            work.extend(&node.next);
        }
        // Propagate only newly discovered (node, moved place) pairs. A full
        // overwrite kills the fact, and a use ends that erroneous path.
        // Process all origins of one place together. A single generation vector
        // bounds scratch space even when many independent places are moved.
        let mut seen = vec![usize::MAX; self.nodes.len()];
        let mut conflicts = vec![None; self.nodes.len()];
        for (group, (moved, starts)) in moves.into_iter().enumerate() {
            for start in starts {
                work.extend(&self.nodes[start].next);
            }
            while let Some(id) = work.pop() {
                if std::mem::replace(&mut seen[id], group) == group {
                    continue;
                }
                let node = &self.nodes[id];
                match &node.event {
                    Event::Initialize(p) if p.covers(moved) => continue,
                    Event::Read { place, span, .. }
                        if place.covers(moved) || moved.covers(place) =>
                    {
                        conflicts[id] = Some((moved.clone(), *span));
                        continue;
                    }
                    _ => {}
                }
                work.extend(&node.next);
            }
        }
        conflicts.into_iter().flatten().collect()
    }
}

//! Abstract binding state and control-flow joins. Types are supplied by the host.
use crate::{
    Region,
    flow::{Event, Graph, Place},
};
use mlc_syntax::parser::out::TempExpr;
use std::collections::HashMap;
#[derive(Default)]
pub struct Flow<T> {
    locals: HashMap<String, T>,
    pub graph: Graph,
    names: Vec<String>,
    bindings: HashMap<String, usize>,
    slots: HashMap<usize, String>,
    scopes: Vec<(Vec<usize>, Option<usize>)>,
    exits: Vec<Option<usize>>,
    loops: Vec<LoopEdges>,
}

#[derive(Default)]
struct LoopEdges {
    breaks: Vec<Option<usize>>,
    continues: Vec<Option<usize>>,
}

impl<T> Flow<T> {
    pub fn local(&self, name: &str) -> Option<&T> {
        self.locals.get(name)
    }
    pub fn binding(&self, name: &str) -> Option<usize> {
        self.bindings.get(name).copied()
    }
    pub fn name(&self, slot: usize) -> &str {
        &self.names[slot]
    }
    pub fn slot(&self, slot: usize) -> Option<&String> {
        self.slots.get(&slot)
    }
    pub fn bind_slot(&mut self, slot: usize, name: String) {
        self.slots.insert(slot, name);
    }
    pub fn loop_exit(&mut self, is_break: bool) -> bool {
        let Some(edges) = self.loops.last_mut() else {
            return false;
        };
        let tail = self.graph.tail.take();
        if is_break {
            edges.breaks.push(tail)
        } else {
            edges.continues.push(tail)
        }
        true
    }
    pub fn declare(&mut self, name: &str, ty: T) {
        self.locals.insert(name.into(), ty);
        let slot = self.names.len();
        if let Some((introduced, _)) = self.scopes.last_mut() {
            introduced.push(slot);
        }
        self.names.push(name.into());
        self.bindings.insert(name.into(), slot);
        self.graph.emit(Event::Initialize(Place::root(slot)));
    }

    pub fn place(&self, expr: &TempExpr) -> Option<Place> {
        match expr {
            TempExpr::Path(path) if path.segments.len() == 1 => self
                .bindings
                .get(&path.segments[0])
                .copied()
                .map(Place::root),
            TempExpr::Group(inner) => self.place(&inner.0),
            TempExpr::Member {
                base,
                name,
                indirect: false,
                ..
            } => {
                let mut place = self.place(&base.0)?;
                place.fields.push(name.clone());
                Some(place)
            }
            _ => None,
        }
    }

    pub fn begin(&mut self, region: Region) {
        self.scopes.push((Vec::new(), self.graph.tail));
        if matches!(region, Region::Loop) {
            self.loops.push(LoopEdges::default());
        }
    }
    pub fn end(&mut self) -> Option<usize> {
        let (introduced, parent) = self.scopes.pop().unwrap();
        for slot in introduced {
            let name = &self.names[slot];
            self.locals.remove(name);
            self.bindings.remove(name);
        }
        std::mem::replace(&mut self.graph.tail, parent)
    }
    pub fn end_loop(&mut self, start: usize, exit: Option<usize>) {
        let LoopEdges { breaks, continues } = self.loops.pop().unwrap();
        for back in continues.into_iter().chain([exit]).flatten() {
            self.graph.edge(back, start);
        }
        self.graph.join(breaks.into_iter().chain([self.graph.tail]));
    }
    pub fn leave(&mut self) {
        let exit = self.end();
        self.exits.push(exit);
    }
    pub fn branch(&mut self, has_else: bool) {
        let no = if has_else {
            self.exits.pop().unwrap()
        } else {
            self.graph.tail
        };
        let yes = self.exits.pop().unwrap();
        self.graph.join([yes, no]);
    }
    pub fn while_loop(&mut self, start: usize) {
        let exit = self.exits.pop().unwrap();
        self.end_loop(start, exit);
    }
    pub fn anonymous(&mut self) {
        self.graph.tail = self.exits.pop().unwrap();
    }
}

use std::collections::{BTreeMap, HashMap};

use mlc_core::ast::linear::{
    Callee, ConstantData, Expr, ExprInst, ExprResult, GlobalInitializers, Intrinsic, LinearBody,
    Stmt, TempId, VariableId,
};
use mlc_core::ast::types::TypeLookup;
use mlc_syntax::parser::out::Span;

mod induction;
use induction::Counter;

use crate::{SafetyError, SafetyErrorKind};

pub(super) fn check(body: &LinearBody, symbols: &dyn TypeLookup) -> Result<(), SafetyError> {
    Checker {
        body,
        symbols: Some(symbols),
        counter: None,
    }
    .block(body.statements(), Moved::default())?;
    Ok(())
}

pub(super) fn check_globals(initializers: &GlobalInitializers) -> Result<(), SafetyError> {
    let checker = Checker {
        body: &initializers.body,
        symbols: None,
        counter: None,
    };
    let mut active = Some(Moved::default());
    for &(left, right) in &initializers.assignments {
        let Some(moved) = active else { break };
        active = checker.assign(left, right, moved)?;
    }
    Ok(())
}

#[derive(Clone, PartialEq, Eq)]
struct Place {
    root: VariableId,
    global: bool,
    projections: Vec<Projection>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Projection {
    Field(usize),
    Index(Element),
    Indirect(Element),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Element {
    Unknown,
    Fixed(i128),
    Current(Expr),
    Earlier(Expr),
}

impl Element {
    fn may_match(self, other: Self) -> bool {
        match (self, other) {
            (Self::Fixed(a), Self::Fixed(b)) => a == b,
            (Self::Current(a), Self::Earlier(b)) | (Self::Earlier(b), Self::Current(a)) => a != b,
            _ => true,
        }
    }
}

impl Projection {
    fn may_match(self, other: Self) -> bool {
        match (self, other) {
            (Self::Index(left), Self::Index(right))
            | (Self::Indirect(left), Self::Indirect(right)) => left.may_match(right),
            _ => self == other,
        }
    }
}

impl Place {
    fn project(mut self, projection: Projection) -> Self {
        self.projections.push(projection);
        self
    }

    fn same_root(&self, other: &Self) -> bool {
        self.global == other.global && self.root == other.root
    }

    fn overlaps(&self, other: &Self) -> bool {
        let common = self.projections.len().min(other.projections.len());
        self.same_root(other)
            && self.projections[..common]
                .iter()
                .zip(&other.projections[..common])
                .all(|(&left, &right)| left.may_match(right))
            // Loading or consuming a pointer does not read its pointee. The address
            // instructions separately check that the pointer itself is available.
            && ![self, other]
                .iter()
                .any(|place| matches!(place.projections.get(common), Some(Projection::Indirect(_))))
    }

    fn restored_by(&self, written: &Self) -> bool {
        self.same_root(written)
            && self.projections.starts_with(&written.projections)
            && !written.projections.iter().any(|projection| {
                matches!(
                    projection,
                    Projection::Index(Element::Unknown | Element::Earlier(_))
                        | Projection::Indirect(Element::Unknown | Element::Earlier(_))
                )
            })
    }
}

#[derive(Default, Clone)]
struct Moved(Vec<Place>);

impl Moved {
    fn insert(&mut self, place: Place) {
        if !self.0.contains(&place) {
            self.0.push(place);
        }
    }

    fn merge(&mut self, other: Self) {
        for place in other.0 {
            self.insert(place);
        }
    }

    fn read(&self, place: Option<&Place>, span: Span) -> Result<(), SafetyError> {
        if place.is_some_and(|place| self.0.iter().any(|moved| moved.overlaps(place))) {
            return Err(SafetyError {
                kind: SafetyErrorKind::UseAfterMove,
                span,
            });
        }
        Ok(())
    }

    fn write(&mut self, place: &Place) {
        self.0.retain(|moved| !moved.restored_by(place));
    }

    fn change_indexes(&mut self, mut update: impl FnMut(Element) -> Element) {
        for place in &mut self.0 {
            for projection in &mut place.projections {
                if let Projection::Index(element) | Projection::Indirect(element) = projection {
                    *element = update(*element);
                }
            }
        }
    }
}

fn join(destination: &mut Option<Moved>, incoming: Option<Moved>) {
    if let Some(incoming) = incoming {
        match destination {
            Some(destination) => destination.merge(incoming),
            None => *destination = Some(incoming),
        }
    }
}

#[derive(Default)]
struct Flow {
    next: Option<Moved>,
    breaks: Option<Moved>,
    continues: Option<Moved>,
}

impl Flow {
    fn next(next: Option<Moved>) -> Self {
        Self {
            next,
            ..Self::default()
        }
    }

    fn merge(&mut self, other: Self) {
        join(&mut self.next, other.next);
        join(&mut self.breaks, other.breaks);
        join(&mut self.continues, other.continues);
    }
}

#[derive(Clone, Copy)]
struct Checker<'a> {
    body: &'a LinearBody,
    symbols: Option<&'a dyn TypeLookup>,
    counter: Option<Counter<'a>>,
}

impl Checker<'_> {
    fn block(&self, statements: &[Stmt], moved: Moved) -> Result<Flow, SafetyError> {
        let mut flow = Flow::next(Some(moved));
        for statement in statements {
            let Some(moved) = flow.next.take() else { break };
            flow.merge(self.statement(statement, moved)?);
        }
        Ok(flow)
    }

    fn statement(&self, statement: &Stmt, moved: Moved) -> Result<Flow, SafetyError> {
        let flow = match statement {
            Stmt::SourcePosition(_) => Flow::next(Some(moved)),
            Stmt::Declare {
                binding,
                initializer,
            } => {
                let mut next = self.read(*initializer, moved)?;
                if let Some(next) = &mut next {
                    next.write(&Place {
                        root: binding.clone(),
                        global: false,
                        projections: vec![],
                    });
                }
                Flow::next(next)
            }
            Stmt::Assign { left, right, .. } => Flow::next(self.assign(*left, *right, moved)?),
            Stmt::Evaluate(expr) => Flow::next(self.read(*expr, moved)?),
            Stmt::Return(expr) => {
                if let Some(expr) = expr {
                    self.read(*expr, moved)?;
                }
                Flow::default()
            }
            Stmt::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let Some(moved) = self.read(*condition, moved)? else {
                    return Ok(Flow::default());
                };
                let known = boolean(self.body.result(*condition));
                let mut flow = Flow::default();
                if known != Some(false) {
                    flow.merge(self.block(then_branch, moved.clone())?);
                }
                if known != Some(true) {
                    flow.merge(self.block(else_branch.as_deref().unwrap_or_default(), moved)?);
                }
                flow
            }
            Stmt::While { condition, body } => self.loop_body(*condition, body, None, moved)?,
            Stmt::For {
                init,
                condition,
                execution,
                body,
            } => {
                let mut init = match init {
                    Some(init) => self.statement(init, moved)?,
                    None => Flow::next(Some(moved)),
                };
                if let Some(moved) = init.next.take() {
                    init.merge(self.loop_body(*condition, body, execution.as_deref(), moved)?);
                }
                init
            }
            Stmt::Match { value, branches } => {
                let mut unmatched = self.read(*value, moved)?;
                let mut flow = Flow::default();
                for (pattern, statements) in branches {
                    let Some(moved) = unmatched.take() else { break };
                    let matched = match pattern {
                        Some(pattern) => self.read(*pattern, moved)?,
                        None => Some(moved),
                    };
                    if let Some(matched) = matched {
                        flow.merge(self.block(statements, matched.clone())?);
                        if pattern.is_some() {
                            unmatched = Some(matched);
                        }
                    }
                }
                join(&mut flow.next, unmatched);
                flow
            }
            Stmt::VariantMatch {
                value,
                branches,
                default,
                ..
            } => {
                let Some(moved) = self.read(*value, moved)? else {
                    return Ok(Flow::default());
                };
                let mut flow = Flow::default();
                for (_, binding, statements) in branches {
                    let mut matched = moved.clone();
                    matched.write(&Place {
                        root: binding.clone(),
                        global: false,
                        projections: vec![],
                    });
                    flow.merge(self.block(statements, matched)?);
                }
                if let Some(default) = default {
                    flow.merge(self.block(default, moved)?);
                }
                flow
            }
            Stmt::Block(statements) => self.block(statements, moved)?,
            Stmt::Break => Flow {
                breaks: Some(moved),
                ..Flow::default()
            },
            Stmt::Continue => Flow {
                continues: Some(moved),
                ..Flow::default()
            },
        };
        Ok(flow)
    }

    fn loop_body(
        &self,
        condition: Expr,
        statements: &[Stmt],
        execution: Option<&Stmt>,
        entry: Moved,
    ) -> Result<Flow, SafetyError> {
        let counter = self.symbols.and_then(|symbols| {
            induction::prove(self.body, symbols, condition, statements, execution)
        });
        let iteration = Self {
            counter: counter.or(self.counter),
            ..*self
        };
        let mut header = entry;
        let mut exit = None;
        let known = boolean(self.body.result(condition));
        loop {
            let Some(tested) = iteration.read(condition, header.clone())? else {
                break;
            };
            if known != Some(true) {
                join(&mut exit, Some(tested.clone()));
            }
            if known == Some(false) {
                break;
            }
            let mut flow = iteration.block(statements, tested)?;
            join(&mut exit, flow.breaks);
            join(&mut flow.next, flow.continues);
            if let Some(execution) = execution
                && let Some(moved) = flow.next.take()
            {
                flow = iteration.statement(execution, moved)?;
                join(&mut exit, flow.breaks);
                join(&mut flow.next, flow.continues);
            }
            let Some(mut back) = flow.next else { break };
            if counter.is_some() {
                back.change_indexes(|element| match element {
                    Element::Current(loop_condition) if loop_condition == condition => {
                        Element::Earlier(condition)
                    }
                    _ => element,
                });
            }
            let previous_len = header.0.len();
            header.merge(back);
            if previous_len == header.0.len() {
                break;
            }
        }
        if counter.is_some()
            && let Some(exit) = &mut exit
        {
            exit.change_indexes(|element| match element {
                Element::Current(loop_condition) | Element::Earlier(loop_condition)
                    if loop_condition == condition =>
                {
                    Element::Unknown
                }
                _ => element,
            });
        }
        Ok(Flow::next(exit))
    }

    fn assign(&self, left: Expr, right: Expr, moved: Moved) -> Result<Option<Moved>, SafetyError> {
        let Some((moved, place)) = self.eval(left, moved, false)? else {
            return Ok(None);
        };
        let mut next = self.read(right, moved)?;
        if let (Some(next), Some(place)) = (&mut next, place) {
            next.write(&place);
        }
        Ok(next)
    }

    fn read(&self, expression: Expr, moved: Moved) -> Result<Option<Moved>, SafetyError> {
        Ok(self.eval(expression, moved, true)?.map(|(moved, _)| moved))
    }

    fn eval(
        &self,
        expression: Expr,
        moved: Moved,
        read_result: bool,
    ) -> Result<Option<(Moved, Option<Place>)>, SafetyError> {
        let mut facts = Facts {
            counter: self.counter,
            ..Facts::default()
        };
        let mut active = Some(moved);
        let mut pending = BTreeMap::new();
        let span = self.body.span(expression);
        let range = self.body.range(expression);
        for (offset, inst) in self.body.instructions(expression).iter().enumerate() {
            join(&mut active, pending.remove(&(range.start + offset)));
            let Some(mut moved) = active.take() else {
                continue;
            };
            match inst {
                ExprInst::ShortCircuit {
                    condition,
                    when,
                    target,
                } => {
                    facts.read(condition, &moved, span)?;
                    let known = boolean(condition);
                    if known != Some(!*when) {
                        pending
                            .entry(*target)
                            .or_insert_with(Moved::default)
                            .merge(moved.clone());
                    }
                    if known == Some(*when) {
                        continue;
                    }
                }
                _ if facts.instruction(inst, &mut moved, span)? => continue,
                _ => {}
            }
            active = Some(moved);
        }
        join(&mut active, pending.remove(&range.end));
        let Some(moved) = active else { return Ok(None) };
        let result = self.body.result(expression);
        let place = facts.place(result);
        if read_result {
            moved.read(place.as_ref(), operand_span(result).unwrap_or(span))?;
        }
        Ok(Some((moved, place)))
    }
}

#[derive(Default)]
struct Facts<'a> {
    places: HashMap<usize, Place>,
    indexes: HashMap<usize, Element>,
    counter: Option<Counter<'a>>,
}

impl Facts<'_> {
    fn place(&self, result: &ExprResult) -> Option<Place> {
        match result {
            ExprResult::Variable { id, .. } | ExprResult::Global { id, .. } => Some(Place {
                root: id.clone(),
                global: matches!(result, ExprResult::Global { .. }),
                projections: vec![],
            }),
            ExprResult::Place(id) => self.places.get(&id.0).cloned(),
            ExprResult::TypedPlace(id) => self.places.get(&id.id.0).cloned(),
            _ => None,
        }
    }

    fn index(&self, result: &ExprResult) -> Element {
        let element = match result {
            ExprResult::Variable { id, .. } => self
                .counter
                .filter(|counter| counter.binding == id)
                .map(|counter| Element::Current(counter.loop_condition)),
            ExprResult::Value(id) => self.indexes.get(&id.0).copied(),
            ExprResult::TypedValue(id) => self.indexes.get(&id.id.0).copied(),
            _ => constant_index(result).map(Element::Fixed),
        };
        element.unwrap_or(Element::Unknown)
    }

    fn save_place(&mut self, dst: TempId, place: Option<Place>) {
        if let Some(place) = place {
            self.places.insert(dst.0, place);
        }
    }

    fn read(&self, result: &ExprResult, moved: &Moved, fallback: Span) -> Result<(), SafetyError> {
        moved.read(
            self.place(result).as_ref(),
            operand_span(result).unwrap_or(fallback),
        )
    }

    fn instruction(
        &mut self,
        inst: &ExprInst,
        moved: &mut Moved,
        fallback: Span,
    ) -> Result<bool, SafetyError> {
        match inst {
            ExprInst::Move { source, span, .. } => {
                self.read(source, moved, *span)?;
                if let Some(place) = self.place(source) {
                    moved.insert(place);
                }
            }
            ExprInst::MemberAddress {
                dst,
                base,
                through_ref,
                field,
                span,
                ..
            } => {
                if *through_ref {
                    self.read(base, moved, *span)?;
                }
                let place = self.place(base).map(|place| {
                    let place = if *through_ref {
                        place.project(Projection::Indirect(Element::Fixed(0)))
                    } else {
                        place
                    };
                    place.project(Projection::Field(*field))
                });
                self.save_place(dst.id, place);
            }
            ExprInst::DerefAddress { dst, source, span } => {
                self.read(source, moved, *span)?;
                let place = self
                    .place(source)
                    .map(|place| place.project(Projection::Indirect(Element::Fixed(0))));
                self.save_place(dst.id, place);
            }
            ExprInst::IndexBase {
                dst,
                source,
                through_ref,
            } => {
                if *through_ref {
                    self.read(source, moved, fallback)?;
                }
                self.save_place(*dst, self.place(source));
            }
            ExprInst::IndexAddress {
                dst,
                pointer,
                through_ref,
                index,
                span,
                ..
            } => {
                self.read(index, moved, *span)?;
                let element = self.index(index);
                let projection = if *through_ref {
                    Projection::Indirect(element)
                } else {
                    Projection::Index(element)
                };
                let place = self
                    .places
                    .get(&pointer.0)
                    .cloned()
                    .map(|place| place.project(projection));
                self.save_place(dst.id, place);
            }
            ExprInst::Prepare {
                dst,
                source,
                target,
            } => {
                self.read(source, moved, fallback)?;
                let index = self.index(source);
                // Only preserve the current-counter proof through a preparation
                // that leaves the integer type unchanged.
                if !matches!(index, Element::Current(_))
                    || target.is_none()
                    || self
                        .counter
                        .is_some_and(|counter| *target == Some(counter.binding.ty))
                {
                    self.indexes.insert(dst.0, index);
                }
            }
            ExprInst::Copy { dst, source } | ExprInst::Read { dst, source } => {
                self.read(source, moved, fallback)?;
                self.indexes.insert(dst.0, self.index(source));
            }
            ExprInst::Unary { input, span, .. } => self.read(input, moved, *span)?,
            ExprInst::EnumPayload { source, .. } => self.read(source, moved, fallback)?,
            ExprInst::RefOf { place, span, .. } => self.read(place, moved, *span)?,
            ExprInst::RefCopy { source, span, .. } => self.read(source, moved, *span)?,
            ExprInst::Binary { left, right, .. } => {
                self.read(left, moved, fallback)?;
                self.read(right, moved, fallback)?;
            }
            ExprInst::CheckNonZero { divisor, span } => self.read(divisor, moved, *span)?,
            ExprInst::Call {
                callee, args, span, ..
            } => {
                if let Callee::Indirect { pointer, .. } = callee {
                    self.read(pointer, moved, *span)?;
                }
                for arg in args {
                    self.read(arg, moved, *span)?;
                }
            }
            ExprInst::Intrinsic { op, args, span, .. } => {
                for arg in args {
                    self.read(arg, moved, *span)?;
                }
                if matches!(op, Intrinsic::Abort | Intrinsic::Panic) {
                    return Ok(true);
                }
            }
            ExprInst::Initialize { values, span, .. } => {
                for value in values {
                    self.read(value, moved, *span)?;
                }
            }
            ExprInst::InitializeUnion { payload, span, .. } => self.read(payload, moved, *span)?,
            ExprInst::Todo { .. } => return Ok(true),
            ExprInst::FunctionAddress { .. } | ExprInst::ShortCircuit { .. } => {}
        }
        Ok(false)
    }
}

fn operand_span(result: &ExprResult) -> Option<Span> {
    match result {
        ExprResult::Variable { span, .. }
        | ExprResult::Global { span, .. }
        | ExprResult::Const { span, .. }
        | ExprResult::ConstantData { span, .. }
        | ExprResult::WideInt { span, .. } => Some(*span),
        _ => None,
    }
}

fn constant_index(result: &ExprResult) -> Option<i128> {
    match result {
        ExprResult::Const { literal, .. }
        | ExprResult::ConstantData {
            value: ConstantData::Scalar(literal),
            ..
        } => literal.value.parse().ok(),
        ExprResult::WideInt { value, .. } => Some(*value),
        _ => None,
    }
}

fn boolean(result: &ExprResult) -> Option<bool> {
    match result {
        ExprResult::Const { literal, .. }
        | ExprResult::ConstantData {
            value: ConstantData::Scalar(literal),
            ..
        } => literal.value.parse().ok(),
        _ => None,
    }
}

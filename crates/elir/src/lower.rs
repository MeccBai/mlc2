use super::*;

enum ProjectionBase {
    Direct,
    ThroughRef,
    Consumed,
}

impl<M: Model> LinearBody<M> {
    fn project(
        &mut self,
        base: ExprResult<M>,
        owner: M::TypeIndex,
        ty: M::TypeIndex,
        field: usize,
        mode: ProjectionBase,
        span: Span,
    ) -> ExprResult<M> {
        let dst = temporary(self.temp(), ty);
        self.instructions.push(ExprInst::MemberAddress {
            dst,
            base,
            owner,
            consumes_base: matches!(mode, ProjectionBase::Consumed),
            through_ref: matches!(mode, ProjectionBase::ThroughRef),
            field,
            span,
        });
        ExprResult::TypedPlace(dst)
    }
    fn aggregate(
        &mut self,
        owner: M::TypeIndex,
        structure: bool,
        values: impl IntoIterator<Item = OperandInput<M>>,
        span: Span,
    ) -> ExprResult<M> {
        let values = self.prepare_values(values);
        let dst = self.temp();
        self.instructions.push(ExprInst::Initialize {
            dst,
            init: Init::Aggregate { owner, structure },
            values,
            span,
        });
        ExprResult::TypedPlace(temporary(dst, owner))
    }

    pub(super) fn prepare_values(
        &mut self,
        values: impl IntoIterator<Item = OperandInput<M>>,
    ) -> Vec<ExprResult<M>> {
        values
            .into_iter()
            .filter_map(|mut input| {
                if matches!(input.transfer, Some(Transfer::Discard)) {
                    input.transfer = None;
                    self.lower_input(input);
                    None
                } else {
                    Some(self.prepare_value(input))
                }
            })
            .collect()
    }

    fn prepare_value(&mut self, input: OperandInput<M>) -> ExprResult<M> {
        let target = input.target;
        let (source, _) = self.lower_input(input);
        let dst = self.temp();
        self.instructions.push(ExprInst::Prepare {
            dst,
            source,
            target,
        });
        value_result(dst, target)
    }

    pub(super) fn lower_input(&mut self, input: OperandInput<M>) -> (ExprResult<M>, Span) {
        let (source, span) = self.lower_operand_source(input.source);
        let source = match input.transfer {
            Some(transfer) => self.lower_transfer(source, transfer, span),
            None => source,
        };
        (source, span)
    }

    pub(super) fn lower_operand_source(
        &mut self,
        source: OperandSource<M>,
    ) -> (ExprResult<M>, Span) {
        match source {
            OperandSource::Repack {
                source,
                owner,
                target,
                reborrow,
                fields,
                extra,
                span,
            } => {
                let (base, _) = self.lower_input(*source);
                let mut values = Vec::new();
                for (field, ty) in fields {
                    let mode = if reborrow.is_none() {
                        ProjectionBase::Consumed
                    } else {
                        ProjectionBase::Direct
                    };
                    let place = self.project(base.clone(), owner, ty, field, mode, span);
                    if field == 0
                        && let Some(mutable) = reborrow
                    {
                        values.push(self.lower_transfer(
                            place,
                            Transfer::RefCopy { ty, mutable },
                            span,
                        ));
                    } else {
                        values.push(self.read(place));
                    }
                }
                if let Some(extra) = extra {
                    values.insert(1, self.prepare_value(*extra));
                }
                let dst = self.temp();
                self.instructions.push(ExprInst::Initialize {
                    dst,
                    init: Init::Aggregate {
                        owner: target,
                        structure: true,
                    },
                    values,
                    span,
                });
                (ExprResult::TypedPlace(temporary(dst, target)), span)
            }
            OperandSource::BoundCall {
                base,
                owner,
                data,
                mutable,
                table,
                row,
                slot,
                method,
                signature,
                values,
                result_type,
                span,
            } => {
                let (base, _) = self.lower_operand_source(*base);
                let slots =
                    self.project(base.clone(), owner, table, 1, ProjectionBase::Direct, span);
                let method =
                    self.project(slots, row, method, slot, ProjectionBase::ThroughRef, span);
                let pointer = self.read(method);
                let receiver = self.project(base, owner, data, 0, ProjectionBase::Direct, span);
                let mut args = vec![self.lower_transfer(
                    receiver,
                    Transfer::RefCopy { ty: data, mutable },
                    span,
                )];
                args.extend(self.prepare_values(values));
                let dst = self.temp();
                self.instructions.push(ExprInst::Call {
                    dst,
                    result_type,
                    callee: Callee::Indirect { pointer, signature },
                    args,
                    pipeline: false,
                    span,
                });
                (value_result(dst, result_type), span)
            }
            OperandSource::Prepared(input, span) => (self.prepare_value(*input), span),
            OperandSource::Composite {
                operands,
                operators,
                span,
            } => {
                let mut operands = operands.into_iter();
                let value = self.infix(infix_steps(&operators), |body, _| {
                    body.lower_operand_source(operands.next().unwrap()).0
                });
                (value, span)
            }
            OperandSource::Unary {
                op,
                input,
                ty,
                span,
            } => (self.push_unary(op, *input, ty, span), span),
            OperandSource::IndirectCall {
                result_type,
                pointer,
                signature,
                pipeline,
                values,
                span,
            } => {
                let (pointer, _) = self.lower_operand_source(*pointer);
                let pointer = self.read(pointer);
                let args = self.prepare_values(values);
                let dst = self.temp();
                self.instructions.push(ExprInst::Call {
                    dst,
                    result_type,
                    callee: Callee::Indirect { pointer, signature },
                    args,
                    pipeline,
                    span,
                });
                (value_result(dst, result_type), span)
            }
            OperandSource::Todo {
                message,
                result_type,
                span,
            } => {
                let dst = self.temp();
                self.instructions.push(ExprInst::Todo {
                    dst,
                    message,
                    result_type,
                    span,
                });
                (ExprResult::Place(dst), span)
            }
            OperandSource::WideInt { value, bits, span } => {
                (ExprResult::WideInt { value, bits, span }, span)
            }
            OperandSource::Intrinsic {
                result_type,
                op,
                values,
                span,
            } => {
                let args = self.prepare_values(values);
                let dst = self.temp();
                self.instructions.push(ExprInst::Intrinsic {
                    dst,
                    result_type,
                    op,
                    args,
                    span,
                });
                (value_result(dst, result_type), span)
            }
            OperandSource::Member {
                base,
                owner,
                member_type,
                through_ref,
                writable,
                field,
                span,
            } => {
                let (base, _) = self.lower_operand_source(*base);
                let dst = ExprIdent {
                    id: self.temp(),
                    ty: member_type,
                    writable,
                };
                self.instructions.push(ExprInst::MemberAddress {
                    dst,
                    base,
                    owner,
                    consumes_base: false,
                    through_ref,
                    field,
                    span,
                });
                (ExprResult::TypedPlace(dst), span)
            }
            OperandSource::Deref {
                source,
                pointee,
                writable,
                span,
            } => {
                let (source, _) = self.lower_operand_source(*source);
                let dst = ExprIdent {
                    id: self.temp(),
                    ty: pointee,
                    writable,
                };
                self.instructions
                    .push(ExprInst::DerefAddress { dst, source, span });
                (ExprResult::TypedPlace(dst), span)
            }
            OperandSource::Index {
                base,
                owner,
                element_type,
                through_ref,
                writable,
                index,
                span,
            } => {
                let (source, _) = self.lower_operand_source(*base);
                let pointer = self.temp();
                self.instructions.push(ExprInst::IndexBase {
                    dst: pointer,
                    source,
                    through_ref,
                });
                let index_target = index.target;
                let (source, index_span) = self.lower_input(*index);
                let constant_index = match &source {
                    ExprResult::Const { literal, .. } if index_target.is_none() => {
                        M::literal(&literal).parse().ok()
                    }
                    _ => None,
                };
                let index = self.temp();
                self.instructions.push(ExprInst::Prepare {
                    dst: index,
                    source,
                    target: index_target,
                });
                let index = value_result(index, index_target);
                let dst = ExprIdent {
                    id: self.temp(),
                    ty: element_type,
                    writable,
                };
                self.instructions.push(ExprInst::IndexAddress {
                    dst,
                    pointer,
                    owner,
                    through_ref,
                    index,
                    index_span,
                    constant_index,
                    check_bounds: false,
                    span,
                });
                (ExprResult::TypedPlace(dst), span)
            }
            OperandSource::Union {
                owner,
                tag,
                payload,
                span,
            } => {
                let payload = self.prepare_value(*payload);
                let dst = self.temp();
                self.instructions.push(ExprInst::InitializeUnion {
                    dst,
                    owner,
                    tag,
                    payload,
                    span,
                });
                (ExprResult::TypedPlace(temporary(dst, owner)), span)
            }
            OperandSource::Control { .. } => {
                unreachable!("control is normalized before linearizing an operand")
            }
            OperandSource::Result { value, span } => (value, span),
            OperandSource::FunctionAddress { function, ty, span } => {
                let dst = self.temp();
                self.instructions.push(ExprInst::FunctionAddress {
                    dst,
                    function,
                    ty,
                    span,
                });
                (ExprResult::TypedValue(temporary(dst, ty)), span)
            }
            OperandSource::Call {
                result_type,
                callee,
                pipeline,
                values,
                span,
            } => {
                let args = self.prepare_values(values);
                let dst = self.temp();
                self.instructions.push(ExprInst::Call {
                    dst,
                    result_type,
                    callee,
                    args,
                    pipeline,
                    span,
                });
                (value_result(dst, result_type), span)
            }
            OperandSource::Aggregate {
                owner,
                structure,
                values,
                span,
            } => (self.aggregate(owner, structure, values, span), span),
            OperandSource::String {
                value,
                expected,
                span,
            } => {
                let dst = self.temp();
                self.instructions.push(ExprInst::Initialize {
                    dst,
                    init: Init::String { value, expected },
                    values: Vec::new(),
                    span,
                });
                (ExprResult::Value(dst), span)
            }
        }
    }

    fn lower_transfer(
        &mut self,
        source: ExprResult<M>,
        transfer: Transfer<M>,
        span: Span,
    ) -> ExprResult<M> {
        let id = self.temp();
        let (dst, instruction) = match transfer {
            Transfer::Discard => unreachable!("discarded argument consumed by prepare_values"),
            Transfer::Move { ty } => {
                let dst = temporary(id, ty);
                (dst, ExprInst::Move { dst, source, span })
            }
            Transfer::RefCopy { ty, mutable } => {
                let dst = temporary(id, ty);
                (
                    dst,
                    ExprInst::RefCopy {
                        dst,
                        source,
                        mutable,
                        span,
                    },
                )
            }
        };
        self.instructions.push(instruction);
        ExprResult::TypedValue(dst)
    }
    fn read(&mut self, source: ExprResult<M>) -> ExprResult<M> {
        match source {
            ExprResult::Place(_)
            | ExprResult::TypedPlace(_)
            | ExprResult::Variable { .. }
            | ExprResult::Global { .. } => {
                let dst = self.temp();
                self.instructions.push(ExprInst::Read { dst, source });
                ExprResult::Value(dst)
            }
            value => value,
        }
    }

    fn infix<'a>(
        &mut self,
        steps: impl IntoIterator<Item = InfixStep<'a>>,
        mut operand: impl FnMut(&mut Self, usize) -> ExprResult<M>,
    ) -> ExprResult<M> {
        let mut values = Vec::new();
        let mut shortcuts = Vec::new();
        for step in steps {
            match step {
                InfixStep::Operand(index) => values.push(operand(self, index)),
                InfixStep::BeforeRight(op) => {
                    let left = self.read(values.pop().unwrap());
                    if matches!(op, Operator::LogicalAnd | Operator::LogicalOr) {
                        let dst = self.temp();
                        self.instructions.push(ExprInst::Copy {
                            dst,
                            source: left.clone(),
                        });
                        let branch = self.instructions.len();
                        self.instructions.push(ExprInst::ShortCircuit {
                            condition: left,
                            when: *op == Operator::LogicalOr,
                            target: 0,
                        });
                        shortcuts.push((dst, branch));
                    } else {
                        values.push(left);
                    }
                }
                InfixStep::Apply(op) => {
                    let right = self.read(values.pop().unwrap());
                    let dst = if matches!(op, Operator::LogicalAnd | Operator::LogicalOr) {
                        let (dst, branch) = shortcuts.pop().unwrap();
                        self.instructions
                            .push(ExprInst::Copy { dst, source: right });
                        let end = self.instructions.len();
                        let ExprInst::ShortCircuit { target, .. } = &mut self.instructions[branch]
                        else {
                            unreachable!()
                        };
                        *target = end;
                        dst
                    } else {
                        let dst = self.temp();
                        self.instructions.push(ExprInst::Binary {
                            dst,
                            left: values.pop().unwrap(),
                            op: op.clone(),
                            right,
                        });
                        dst
                    };
                    values.push(ExprResult::Value(dst));
                }
            }
        }
        values.pop().unwrap()
    }

    fn push_unary(
        &mut self,
        op: Operator,
        source: OperandSource<M>,
        ty: M::TypeIndex,
        span: Span,
    ) -> ExprResult<M> {
        let projected = matches!(
            source,
            OperandSource::Member { .. }
                | OperandSource::Index { .. }
                | OperandSource::Deref { .. }
        );
        let (input, _) = self.lower_operand_source(source);
        let dst = ExprIdent {
            id: self.temp(),
            ty,
            writable: false,
        };

        let instruction = match op {
            Operator::AddressOf | Operator::MutOf if projected => ExprInst::SubRef {
                dst,
                place: input,
                mutable: op == Operator::MutOf,
                span,
            },
            Operator::AddressOf => ExprInst::RefOf {
                dst,
                place: input,
                span,
            },
            Operator::MutOf => ExprInst::MutRefOf {
                dst,
                place: input,
                span,
            },
            Operator::EnumValue => ExprInst::EnumPayload { dst, source: input },
            op => ExprInst::Unary {
                dst,
                op,
                input,
                span,
            },
        };
        self.instructions.push(instruction);
        ExprResult::TypedValue(dst)
    }
}

fn temporary<M: Model>(id: TempId, ty: M::TypeIndex) -> ExprIdent<M> {
    ExprIdent {
        id,
        ty,
        writable: false,
    }
}

fn value_result<M: Model>(id: TempId, ty: Option<M::TypeIndex>) -> ExprResult<M> {
    ty.map_or(ExprResult::Value(id), |ty| {
        ExprResult::TypedValue(temporary(id, ty))
    })
}

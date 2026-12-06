use super::*;

impl EirPlanner<'_> {
    pub(in crate::ast::linear) fn initializer(
        &self,
        list: &InitialList,
        expected: Option<TypeIndex>,
        span: Span,
    ) -> Option<OperandSource> {
        let (owner, values) = match list {
            InitialList::Array { ty, values } => (*ty, values),
            InitialList::List { onwer, values } => (onwer.or(expected)?, values),
            InitialList::String { value } => {
                return Some(OperandSource::String {
                    value: value.clone(),
                    expected,
                    span,
                });
            }
        };
        let (structure, fields) =
            match self.symbols.get_type(owner).unqualified() {
                CompileType::Enum(enumeration) => {
                    let value = self.operand(&values[0], Some(enumeration.underlying))?;
                    return Some(OperandSource::Prepared(Box::new(value), span));
                }
                CompileType::List(list) if values.len() <= list.length => {
                    (false, vec![list.element_type; values.len()])
                }
                CompileType::Unit(unit) => {
                    if let Some(variant) = &unit.variant {
                        let value = &values[0];
                        let source = self.expression_type(value)?;
                        let source = self
                            .symbols
                            .get_type(source)
                            .unqualified()
                            .format(self.symbols);
                        let (index, candidate) =
                            variant.candidates.iter().copied().enumerate().find(
                                |(_, candidate)| {
                                    self.symbols
                                        .get_type(*candidate)
                                        .unqualified()
                                        .format(self.symbols)
                                        == source
                                },
                            )?;
                        let payload = Box::new(self.operand(value, Some(candidate))?);
                        return Some(OperandSource::Union {
                            owner,
                            tag: crate::ast::types::UnionType::tag_for_index(index),
                            payload,
                            span,
                        });
                    }
                    (
                        true,
                        unit.members
                            .iter()
                            .map(|member| member.member_type)
                            .collect(),
                    )
                }
                _ => return None,
            };
        if fields.len() != values.len() {
            return None;
        }
        let values = values
            .iter()
            .zip(fields)
            .map(|(expr, ty)| self.operand(expr, Some(ty)))
            .collect::<Option<Vec<_>>>()?;
        Some(OperandSource::Aggregate {
            owner,
            structure,
            values,
            span,
        })
    }
}

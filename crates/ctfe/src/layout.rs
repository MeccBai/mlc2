use super::*;
use mlc_semantic::ast::ops::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Layout {
    Integer {
        size: usize,
        signed: bool,
        boolean: bool,
    },
    Float {
        size: usize,
    },
    String {
        size: usize,
        data_offset: usize,
        length_offset: usize,
    },
    Array {
        size: usize,
        stride: usize,
        length: usize,
        element: Box<Layout>,
    },
    Aggregate {
        size: usize,
        fields: Vec<(usize, Layout)>,
    },
}
impl Layout {
    pub(super) fn of(ty: TypeIndex, symbols: &(impl TypeLookup + ?Sized)) -> Result<Self, String> {
        Ok(match symbols.get_type(ty).unqualified(symbols) {
            CompileType::Base(base) => match base.data_type() {
                DataType::Float => Self::Float { size: base.size() },
                _ => Self::Integer {
                    size: base.size(),
                    signed: base.signed(),
                    boolean: base.data_type() == DataType::Boolean,
                },
            },
            CompileType::Enum(e) => Self::of(e.underlying, symbols)?,
            CompileType::Ref(_) | CompileType::Function(_) => {
                return Err("Constant function results cannot contain pointers".into());
            }
            CompileType::Str => {
                let pair = symbols.target_layout().str_layout();
                Self::String {
                    size: pair.size,
                    data_offset: pair.data.offset,
                    length_offset: pair.length.offset,
                }
            }
            CompileType::List(list) => Self::Array {
                size: ty.size(symbols),
                stride: list.element_type.layout(symbols).stride(),
                length: list.length,
                element: Box::new(Self::of(list.element_type, symbols)?),
            },
            CompileType::Unit(unit) if unit.variant.is_none() => {
                let fields = unit
                    .members
                    .iter()
                    .zip(unit.field_layouts(symbols))
                    .map(|(member, field)| {
                        Ok((field.offset, Self::of(member.member_type, symbols)?))
                    })
                    .collect::<Result<_, String>>()?;
                Self::Aggregate {
                    size: ty.size(symbols),
                    fields,
                }
            }
            _ => return Err("This constant result has no serializable concrete layout".into()),
        })
    }
    pub(super) fn size(&self) -> usize {
        match self {
            Self::Integer { size, .. }
            | Self::Float { size }
            | Self::Aggregate { size, .. }
            | Self::Array { size, .. }
            | Self::String { size, .. } => *size,
        }
    }
}

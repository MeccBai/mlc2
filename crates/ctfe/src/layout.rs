use super::*;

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
    Pointer {
        size: usize,
        align: usize,
    },
    String,
    Aggregate {
        size: usize,
        fields: Vec<(usize, Layout)>,
    },
}
impl Layout {
    pub(super) fn of(ty: TypeIndex, symbols: &(impl TypeLookup + ?Sized)) -> Result<Self, String> {
        Ok(match symbols.get_type(ty).unqualified() {
            CompileType::Base(base) => match base.data_type() {
                DataType::Float => Self::Float { size: base.size() },
                _ => Self::Integer {
                    size: base.size(),
                    signed: base.signed(),
                    boolean: base.data_type() == DataType::Boolean,
                },
            },
            CompileType::Enum(_) => Self::Integer {
                size: ty.size(symbols),
                signed: false,
                boolean: false,
            },
            CompileType::Ref(_) | CompileType::Function(_) => Self::Pointer {
                size: symbols.target_layout().ptr_size,
                align: symbols.target_layout().ptr_align,
            },
            CompileType::Str => Self::String,
            CompileType::List(list) => Self::Aggregate {
                size: ty.size(symbols),
                fields: (0..list.length)
                    .map(|i| {
                        Ok((
                            i * list.element_type.size(symbols),
                            Self::of(list.element_type, symbols)?,
                        ))
                    })
                    .collect::<Result<_, String>>()?,
            },
            CompileType::Unit(unit) if unit.variant.is_none() => {
                let mut offset: usize = 0;
                let mut fields = Vec::new();
                for member in &unit.members {
                    offset = offset.next_multiple_of(member.member_type.align(symbols));
                    fields.push((offset, Self::of(member.member_type, symbols)?));
                    offset += member.member_type.size(symbols);
                }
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
            Self::Integer { size, .. } | Self::Float { size } | Self::Aggregate { size, .. } => {
                *size
            }
            Self::Pointer { size, .. } => *size,
            Self::String => std::mem::size_of::<usize>() + 8,
        }
    }
    pub(super) fn pointers(&self) -> bool {
        match self {
            Self::Pointer { .. } => true,
            Self::Aggregate { fields, .. } => fields.iter().any(|(_, l)| l.pointers()),
            _ => false,
        }
    }
}

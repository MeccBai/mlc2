#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum Operator {
    Add,
    Subtract,
    Negate,
    Multiply,
    Divide,
    Remainder,
    ShiftLeft,
    ShiftRight,

    Equal,
    NotEqual,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,

    Index,
    AddressOf,
    MutOf,
    Dot,
    Dereference,
    Arrow,

    BitAnd,
    BitOr,
    BitXor,
    BitNot,
    /// Compiler-only reinterpretation of a scalar as its unsigned bit pattern.
    BitPattern,
    /// Compiler-only access to an enum's underlying value.
    EnumValue,

    LogicalAnd,
    LogicalOr,
    LogicalNot,
    /// Mutable Unit subscript overload, selected during resolution.
    IndexMut,
    /// Mutable counterpart of the unary dereference overload.
    DerefMut,
    /// Invocation on a callable value.
    Call,
    CallMut,
    CallOnce,
    ConditionalReturn,
}

impl Operator {
    pub fn is_call(&self) -> bool {
        matches!(self, Self::Call | Self::CallMut | Self::CallOnce)
    }

    /// Larger values bind more tightly. Binary operators are left associative.
    pub fn precedence(&self) -> u8 {
        use Operator::*;
        match self {
            LogicalOr => 1,
            LogicalAnd => 2,
            BitOr => 3,
            BitXor => 4,
            BitAnd => 5,
            Equal | NotEqual => 6,
            Less | LessOrEqual | Greater | GreaterOrEqual => 7,
            ShiftLeft | ShiftRight => 8,
            Add | Subtract => 9,
            Multiply | Divide | Remainder => 10,
            _ => 11,
        }
    }

    pub fn is_comparison(&self) -> bool {
        matches!(
            self,
            Self::Equal
                | Self::NotEqual
                | Self::Less
                | Self::LessOrEqual
                | Self::Greater
                | Self::GreaterOrEqual
        )
    }

    pub fn changes_binary_result_type(&self) -> bool {
        self.is_comparison() || matches!(self, Self::LogicalAnd | Self::LogicalOr | Self::Index)
    }

    pub fn is_logical(&self) -> bool {
        matches!(self, Self::LogicalAnd | Self::LogicalOr | Self::LogicalNot)
    }
}

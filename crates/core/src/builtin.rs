//! Compiler-owned callable identities; these are not external function symbols.

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AtomicOp {
    Load,
    Store,
    Swap,
    Add,
    Sub,
    CompareExchange,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Order {
    Relaxed,
    Acquire,
    Release,
    AcqRel,
    SeqCst,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtomicInstruction {
    Load(Order),
    Store(Order),
    Swap(Order),
    Add(Order),
    Sub(Order),
    CompareExchange { success: Order, failure: Order },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Builtin {
    Predicate(&'static str),
    ReturnOf,
    ArgsOf,
    Types,
    Tuple,
    VTable,
    ResVTable,
    VPtr,
    VMutPtr,
    ResVPtr,
    Atomic(AtomicOp),

    CtfePrint,
    CtfePrintln,
    CtfeError,
    Todo,
    Abort,
    Panic,
    SourceLocation,
    HostOs,
    IsDebug,
    Alloc,
    NullAlloc,
    UnsafeCreate,
    UnsafeDelete,
    GetAddr,
    Address,
    Cast,
    Dealloc,
    ConstCStr,
    StrLen,
    StrFirstByte,
    StrAsPtr,
    StrFromParts,
    StrEq,
    StrAt,
    StrView,
    StrMutView,
    StrMutFromParts,
    Size,
    BitAnd,
    BitXor,
    BitOr,
    BitNot,
    BitShl,
    BitShr,
}

impl Builtin {
    pub fn bit_operator(self) -> Option<mlc_syntax::operators::Operator> {
        use mlc_syntax::operators::Operator;
        Some(match self {
            Self::BitAnd => Operator::BitAnd,
            Self::BitXor => Operator::BitXor,
            Self::BitOr => Operator::BitOr,
            Self::BitNot => Operator::BitNot,
            Self::BitShl => Operator::ShiftLeft,
            Self::BitShr => Operator::ShiftRight,
            _ => return None,
        })
    }
}

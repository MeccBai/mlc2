//! Exhaustive user-facing messages: adding an error variant requires a message.
use super::*;
use std::fmt;

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Resolve(error) => error.fmt(f),
            Self::IllegalUse(error) => error.fmt(f),
        }
    }
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use ResolveError::*;
        f.write_str(match self {
            UnknownUsingTarget { name } => return write!(f, "Unknown using target `{name}`"),
            UnknownEnum { name } => return write!(f, "Enum `{name}` is not in scope"),
            NotAnEnum { name } => return write!(f, "`{name}` is not an enum"),
            UnknownEnumVariant { owner, variant } => {
                return write!(f, "Enum `{owner}` has no variant `{variant}`");
            }
            UnknownType => "Unknown type",
            UnknownGeneric => "Unknown generic",
            UnknownConstraint => "Unknown generic constraint",
            LegacyConstraint => "Legacy generic constraints are no longer supported",
            MissingType => "Missing type; cannot infer it from the initializer",
            UnknownVariable => "Unknown variable",
            UnknownFunction => "Unknown function",
            ReferenceMethod { name } => {
                return write!(
                    f,
                    "Use `->{name}(...)` to call this method through a reference"
                );
            }
            UnknownInterface => "Unknown interface",
            Constraint(error) => return error.fmt(f),
        })
    }
}

impl fmt::Display for ConstraintError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ConflictingRequirements { reason } => {
                return write!(f, "Conflicting generic requirements: {reason}");
            }
            Self::CyclicRequirements { name } => {
                return write!(f, "Cyclic generic requirements involving `{name}`");
            }
            _ => {}
        }
        f.write_str(match self {
            Self::InvalidRequirement => "Invalid generic requirement",
            Self::InvalidArgument => "Invalid generic constraint argument",
            Self::NoRequirements => "Missing generic requirements",
            Self::NoArgument => "Missing generic constraint argument",
            Self::ConflictingRequirements { .. } | Self::CyclicRequirements { .. } => {
                unreachable!()
            }
        })
    }
}

impl fmt::Display for CAbiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::GenericUnit => "C ABI units cannot be generic",
            Self::GenericFunction => "C ABI functions cannot be generic",
            Self::UnitHasInterface => "C ABI units cannot define interfaces",
            Self::NonCAbiUnitParameter => "C ABI parameters cannot use non-C-ABI units",
        })
    }
}

impl fmt::Display for IllegalUseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        use IllegalUseError::*;
        f.write_str(match self {
            OwnedReceiverThroughReference => "Cannot call a by-value method through ->",
            InvalidUnion { reason } => return f.write_str(reason),
            InvalidStringOperation => "this operation is unavailable for str; use str::len or str::as_ptr explicitly",
            InvalidFunctionPointerOperation => "Function pointers support calling, copying and borrowing, not arithmetic or value matching",
            FunctionPointerRequiresInitializer => "Every function pointer array element must be initialized; null function pointers are not supported",
            ReservedDeconstruct => "Unit deconstruct is generated automatically and cannot be defined by the user",
            RecursiveUnitLayout => "Recursive by-value Unit layout has no finite size; use a reference to break the cycle",
            ControlValue {reason}=>return f.write_str(reason),
            MacroDiagnostic { message } => return f.write_str(message),
            ConstantEvaluation { reason } if reason.is_empty()=>return Ok(()),
            ConstantEvaluation { reason } if reason.starts_with("[Safe]") => return f.write_str(reason),
            ConstantEvaluation { reason } => return write!(f, "Compile-time evaluation: {reason}"),
            NonConstantMatchCase => "Match case values must be compile-time constants",
            NonExhaustiveEnumMatch { missing } => {
                return write!(f, "Enum match is not exhaustive; missing: {missing}");
            }
            BooleanMatch => "Cannot match a bool. Use if/else instead",
            MissingDefaultBranch => "Match requires a default branch: _ => { ... }",
            ResourceRequiresOwner => "A temporary resource requires an explicit res owner",
            ResourceInferenceRequiresInitializer => "Bare res is only allowed in a variable declaration with a resource initializer",
            UnsupportedResourceOperation => "This operation is not supported for an owned resource",
            ResourceAggregateUnsupported => "Use std::mem::null_alloc for elements that own resources",
            EnumValueRequiresPrefix => "Enum values require an explicit prefix; use Enum::Variant or module::Enum::Variant",
            TypeMismatched { expected, found } => {
                return write!(f, "Type mismatch: expected {expected}, found {found}");
            }
            IntegerConstantOutOfRange { value, target } => return write!(f, "Integer constant {value} is out of range for {target}; truncation is not allowed"),
            NumericConstantLoss { target } => return write!(f, "Numeric constant cannot be represented by {target} without overflow or precision loss; use an explicit cast"),
            ResourceReferenceSource => "A resource reference must be acquired directly, without an intermediate binding",
            ResourceFfiDenied => "This resource policy forbids FFI references (ffi = false)",
            ExpectedForeignResult => "This resource policy requires a direct FFI call declared in a C header (ffi = only)",
            InvalidDispatch { reason } => return write!(f, "Dynamic dispatch: {reason}"),
            InvalidBuiltinArgument { name } => return write!(f, "Invalid argument or target type for builtin `{name}`"),
            DuplicateSymbol { name } => return write!(f, "Symbol `{name}` is already defined"),
            DuplicateVariable { name } => return write!(f, "Variable `{name}` is already defined; shadowing is not allowed"),
            CAbi(error) => return error.fmt(f),
            InterruptExport => "Interrupt handlers cannot be exported",
            InterruptCall => "Interrupt handlers cannot be called directly",
            InvalidStringLiteral => "Invalid string literal or escape sequence",
            ArrayInitializerRequiresBrackets => "Array initializers must use '[' and ']', not '{' and '}'",
            InvalidExportTable => "Invalid export table",
            DuplicateFileId => "Duplicate translation unit file ID",
            CyclicUsing => "Cyclic using aliases",
            UnsupportedUsingTarget => "Unsupported using target",
            InvalidSelfBinding => "Invalid self binding",
            TypeUsedAsValue => "A type cannot be used as a value",
            UnsupportedSymbolValue => "Using this symbol as a value is not supported",
            InvalidResource { reason } => return write!(f, "Invalid resource: {reason}"),
            UnsafeRequired { operation } => return write!(f, "`{operation}` requires #[unsafe]# on the function or std::meta::Unsafe on its locally defined Unit"),
            EnvironmentOwnsResource => "ENV cannot contain an owned resource",
            AtomicOrderConstant => "Expected a compile-time constant of type std::atomic::Order",
            InvalidAtomicOrder => "Invalid atomic order. Load accepts Relaxed, Acquire or SeqCst. Store accepts Relaxed, Release or SeqCst",
            InvalidFailureOrder => "Invalid compare_exchange failure order. Use Relaxed, Acquire or SeqCst no stronger than the success order",
            InvalidAtomic => "Atomic operations require an 8-, 16-, 32- or 64-bit integer field at the start of the unit",
            InvalidUnlock => "An unlock method requires $mut self on an async unit",
            ThreadLocalValue { name } => return write!(f, "[Safe] Cannot transfer thread-local type `{name}` across threads"),
            AsyncStorage => "An async result requires a dedicated local binding",
            MutableGlobal => "Global var is not allowed. Use global val or global const",
            ExportGlobalVal => "Cannot export global val. Export a global const or a function instead",
            GlobalValDependency => "Global initializers cannot access global val bindings",
            ImpureInitializer { name } => return write!(f, "Global initializer cannot call `{name}`: the call may access a global val or invoke a function pointer"),
            GlobalReference => "A global val cannot have a reference type",
            NestedEnvironment => "ENV blocks cannot be nested",
            EnvironmentArguments => "Supply either all ENV arguments or none",
            MissingEnvironment { name } => return write!(f, "Missing ENV binding {name}; pass all ENV arguments explicitly"),
            EnvironmentTypeMismatch { name, expected, found } => return write!(f, "ENV binding {name} has type {found}, expected {expected}; pass all ENV arguments explicitly"),
            SymbolNotCallable => "This symbol is not callable",
            GenericCountMismatch => "Generic argument count mismatch",
            Capability { reason } => return write!(f, "{reason}"),
            GenericInferenceMissing { name } => return write!(f, "Cannot infer generic parameter `{name}` from the arguments; specify generic arguments explicitly"),
            GenericInferenceConflict { name, expected, found } => return write!(f, "Conflicting inferred types for generic parameter `{name}`: `{expected}` and `{found}`"),
            NonGenericInstantiation => "Cannot instantiate a non-generic symbol",
            PrivateInstantiation => "Cannot instantiate a non-exported symbol from another translation unit",
            PrivateTypeInExport { name } => return write!(f, "Exported declaration exposes non-exported type `{name}`"),
            PrivateUnitInitializer { unit, member } => return write!(f, "Cannot directly initialize {unit} outside its interfaces because field {member} is private"),
            InvalidOperator { reason } => return write!(f, "Invalid operator overload: {reason}"),
            MemberAccessViolation => "Invalid member access: check pub and export visibility and use -> for self",
            ArrayIndexOutOfBounds { index, length } => return write!(f, "[Safe] Array index {index} is out of bounds for length {length}"),
            InvalidIndexAccess => "Indexing requires an array or reference and an integer index",
            InvalidDereference => "Only reference types can be dereferenced",
            UnsupportedGenericCall => "Unsupported generic call",
            MacroExpansionRequired => "Macro syntax must be expanded before runtime semantic analysis",
            MacroConstraint { field, ty, requirement, reason, expansion } => return write!(f,
                "Macro field {field} of type {ty} does not satisfy {requirement}: {reason} (expanded from {expansion})"
            ),
            IllegalVisibility => "This visibility modifier is not allowed on this declaration",
            CannotInferType => "Cannot infer the expression type",
            VariableMustBeInitialized => "Variable declarations require an initializer",
            NonConstantInitializer => "A const initializer must be a compile-time constant",
            ExpressionMustConditional => "A condition expression is required here",
            ReferenceCannotBeCalculated => "References cannot participate in this operation",
            DivisionByZero => "[Safe] division by zero",
            InvalidAssignment => "The assignment target is not writable or is not an assignable location",
            LoopControlOutsideLoop => "break/continue can only be used inside a loop",
            ReturnOutsideFunction => "return can only be used inside a function or interface",
            TailReturnRequired => "A non-void function or interface must end with a return or an abort call",
            ReturnValueRequired => "This function requires a return value",
            UnexpectedReturnValue => {
                "Cannot return a value without a declared return type; declare a return type or use return;"
            }
            InvalidIterator { requirement, reason } => {
                return write!(f, "for requires {requirement}: {reason}");
            }
            DuplicateDefaultBranch => "match can have only one default branch",
            CallableArity { expected, found } => return write!(f, "Callable argument count mismatch: expected {expected}, found {found}"),
            CallableArgument { position, expected, found } => return write!(f, "Callable argument {position} type mismatch: expected {expected}, found {found}"),
            ArgumentCountMismatch => "Argument count does not match the parameter list",
        })
    }
}

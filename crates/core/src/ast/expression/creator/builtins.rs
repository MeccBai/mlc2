use crate::ast::{
    TypeIndex,
    attribute::FuncAttribute,
    builtins::Builtin,
    config::Config,
    expression::{Expression, FuncCall, InitialList},
    function::FuncSymbol,
    symbols::{EnumBool, Resolution, StatementContext},
    types::{CompileType, ValueType, base_type::DataType},
};
use crate::diagnostic::error::{CompileError, IllegalUseError};
use crate::parser::out::{Span, Spanned, TempExpr};
use std::collections::{HashMap, HashSet};

impl Expression {
    pub(super) fn new_builtin_call(
        config: &mut Config,
        kind: Builtin,
        target: TypeIndex,
        args: Vec<Spanned<TempExpr>>,
        span: Span,
        symbols: &mut dyn Resolution,
        context: Option<&StatementContext>,
    ) -> Self {
        let definition = crate::ast::builtins::FUNCTIONS
            .iter()
            .find(|d| d.kind == kind)
            .unwrap();
        if args.len() != definition.arguments {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::ArgumentCountMismatch),
                span,
            );
            return Self::Poison(span);
        }
        if kind == Builtin::SourceLocation {
            let source = std::fs::read_to_string(config.current_file()).unwrap_or_default();
            let file = crate::diagnostic::display_paths(config.current_file());
            let position = crate::lexer::LineTable::new(&source).span_start(span);
            let location = position
                .map(|p| format!("{file}:{}:{}", p.line, p.column))
                .unwrap_or_else(|| file.into_owned());
            return Self::InitListE(InitialList::from_string(location), span);
        }
        if matches!(kind, Builtin::Abort | Builtin::Panic) {
            let str_type = symbols.local_type("str").expect("native str");
            let mut values: Vec<_> = args
                .into_iter()
                .map(|arg| Self::new(config, arg, symbols, context).const_fold(config, symbols))
                .collect();
            if config.is_poisoned() {
                return Self::Poison(span);
            }
            for value in &values {
                let ty = value.type_inference(config, symbols);
                if ty.is_empty() || !matches!(symbols.get_type(ty).unqualified(), CompileType::Str)
                {
                    return Self::invalid_builtin(config, definition.name, span);
                }
            }
            if kind == Builtin::Abort {
                let source = std::fs::read_to_string(config.current_file()).unwrap_or_default();
                let file = crate::diagnostic::display_paths(config.current_file());
                let position = crate::lexer::LineTable::new(&source).span_start(span);
                let location = position
                    .map(|p| format!("{file}:{}:{}", p.line, p.column))
                    .unwrap_or_else(|| file.into_owned());
                values.push(Self::InitListE(InitialList::from_string(location), span));
            }
            let name = format!(
                "__mlc_terminal_{kind:?}_{:?}_{}",
                context.map(|c| c.belong()),
                span.start
            );
            let index = symbols.local_mut().functions.insert(
                name.clone(),
                FuncSymbol {
                    constant: false,
                    span,
                    name,
                    params: values
                        .iter()
                        .enumerate()
                        .map(|(i, _)| (str_type, format!("arg{i}")))
                        .collect(),
                    ret_type: None,
                    generics: vec![],
                    generic_map: HashMap::new(),
                    attributes: HashSet::from([FuncAttribute::Builtin(kind)]),
                    exported: false,
                },
            );
            return Self::FuncCallE(
                FuncCall {
                    pipeline: false,
                    callee: None,
                    func: EnumBool::False(index),
                    args: values,
                },
                span,
            );
        }
        // Type-only intrinsic: resolve layout now and leave no callable symbol in the AST.
        if kind == Builtin::Size {
            if target.is_empty() || symbols.get_type(target).is_generic(symbols) {
                return Self::invalid_builtin(config, definition.name, span);
            }
            let value = target.size(symbols).to_string();
            let ty = symbols.get_base(DataType::Integer, config.ptr_size * 8, false);
            return Self::ConstValueE(crate::ast::expression::ConstValue { ty, value }, span);
        }
        if let Some(op) = kind.bit_operator() {
            use crate::ast::expression::{CompAtom, Composite, UnaryExpr};
            let values: Vec<_> = args
                .into_iter()
                .map(|arg| Self::new(config, arg, symbols, context).const_fold(config, symbols))
                .collect();
            if config.is_poisoned() {
                return Self::Poison(span);
            }
            let mut bits = None;
            let mut types = Vec::with_capacity(values.len());
            for value in &values {
                let ty = value.type_inference(config, symbols);
                if ty.is_empty() {
                    return Self::invalid_builtin(config, definition.name, span);
                }
                let CompileType::Base(base) = symbols.get_type(ty).unqualified() else {
                    return Self::invalid_builtin(config, definition.name, span);
                };
                if bits.is_some_and(|bits| bits != base.bits()) {
                    return Self::invalid_builtin(config, definition.name, span);
                }
                bits = Some(base.bits());
                types.push(ty);
            }
            let mut members: Vec<_> = values
                .into_iter()
                .zip(types)
                .map(|(value, ty)| {
                    CompAtom::UnaryExprA(
                        UnaryExpr::checked_operator(
                            crate::ast::expression::operators::Operator::BitPattern,
                            CompAtom::from_expr(value),
                            ty,
                            symbols,
                        ),
                        span,
                    )
                })
                .collect();
            return if kind == Builtin::BitNot {
                let value = members.remove(0);
                let ty = value.type_inference(config, symbols);
                Self::UnaryExprE(UnaryExpr::checked_operator(op, value, ty, symbols), span)
            } else {
                Self::CompositeE(
                    Composite {
                        members,
                        operators: vec![op],
                    },
                    span,
                )
            };
        }
        if kind == Builtin::Todo {
            let ty = symbols.get_base(DataType::Integer, 32, true);
            let source = std::fs::read_to_string(config.current_file()).unwrap_or_default();
            let lines = crate::lexer::LineTable::new(&source);
            let position = lines.span_start(span);
            let location = position
                .map(|p| format!("{}:{}:{}", config.current_file(), p.line, p.column))
                .unwrap_or_else(|| config.current_file().clone());
            let index = symbols.local_mut().functions.insert(
                format!(
                    "__mlc_todo_{:?}_{}",
                    context.map(|c| c.belong()),
                    span.start
                ),
                FuncSymbol {
                    constant: false,
                    span,
                    name: format!("__mlc_todo_{}", span.start),
                    params: vec![],
                    ret_type: Some(ty),
                    generics: vec![],
                    generic_map: HashMap::new(),
                    attributes: HashSet::from([FuncAttribute::Builtin(kind)]),
                    exported: false,
                },
            );
            return Self::FuncCallE(
                FuncCall {
                    pipeline: false,
                    callee: None,
                    func: EnumBool::False(index),
                    args: vec![Self::InitListE(
                        InitialList::from_string(format!("{location}: not implemented (todo)")),
                        span,
                    )],
                },
                span,
            );
        }
        let args = args
            .into_iter()
            .map(|arg| Expression::new(config, arg, symbols, context).const_fold(config, symbols))
            .collect();
        Self::new_builtin_with_values(config, definition, target, args, span, symbols)
    }

    pub(super) fn new_builtin_with_values(
        config: &mut Config,
        definition: &crate::ast::builtins::BuiltinDefinition,
        target: TypeIndex,
        mut args: Vec<Self>,
        span: Span,
        symbols: &mut dyn Resolution,
    ) -> Self {
        let kind = definition.kind;
        let target = if matches!(kind, Builtin::ConstCStr | Builtin::StrAsPtr) {
            symbols.get_base(DataType::Integer, 8, true)
        } else if kind == Builtin::StrFirstByte {
            symbols.get_base(DataType::Integer, 8, false)
        } else if kind == Builtin::StrLen {
            symbols.get_base(DataType::Integer, 64, false)
        } else if matches!(
            kind,
            Builtin::StrFromParts | Builtin::CtfePrint | Builtin::CtfePrintln
        ) {
            symbols.local_type("str").expect("native str type")
        } else {
            target
        };
        if config.is_poisoned() {
            return Self::Poison(span);
        }
        let mut source = args[0].type_inference(config, symbols);
        if source.is_empty() {
            return Self::invalid_builtin(config, definition.name, span);
        }
        let mut extra_param = None;
        if kind == Builtin::StrFromParts {
            let byte = symbols.get_base(DataType::Integer, 8, true);
            let pointer = byte.make_ref(symbols, false);
            let length = symbols.get_base(DataType::Integer, 64, false);
            if !args[0].type_check(&pointer, config, symbols)
                || !args[1].type_check(&length, config, symbols)
            {
                return Self::invalid_builtin(config, definition.name, span);
            }
            args[1].check_constant_range(length, config, symbols, span);
            if config.is_poisoned() {
                return Self::Poison(span);
            }
            args[1] = args[1].clone().normalize_initializer(length, symbols);
            extra_param = Some((length, "length".into()));
        }
        if kind == Builtin::Address {
            let address_type = symbols.get_base(DataType::Integer, config.ptr_size * 8, false);
            if !source.is_integer(symbols) {
                return Self::invalid_builtin(config, definition.name, span);
            }
            if matches!(args[0], Self::ConstValueE(..)) {
                args[0].check_constant_range(address_type, config, symbols, span);
                if config.is_poisoned() {
                    return Self::Poison(span);
                }
                args[0] = args[0].clone().normalize_initializer(address_type, symbols);
                source = args[0].type_inference(config, symbols);
            }
            if symbols.get_type(source).unqualified()
                != symbols.get_type(address_type).unqualified()
                || target.has_res(symbols)
            {
                return Self::invalid_builtin(config, definition.name, span);
            }
        }
        let valid = match kind {
            Builtin::IsDebug
            | Builtin::HostOs
            | Builtin::SourceLocation
            | Builtin::Todo
            | Builtin::Abort
            | Builtin::Panic
            | Builtin::Size
            | Builtin::BitAnd
            | Builtin::BitXor
            | Builtin::BitOr
            | Builtin::BitNot
            | Builtin::BitShl
            | Builtin::BitShr => unreachable!(),
            Builtin::ConstCStr | Builtin::StrAsPtr => {
                matches!(symbols.get_type(source).unqualified(), CompileType::Str)
            }
            Builtin::StrLen | Builtin::StrFirstByte | Builtin::CtfePrint | Builtin::CtfePrintln => {
                matches!(symbols.get_type(source).unqualified(), CompileType::Str)
            }
            Builtin::Alloc | Builtin::ZeroAlloc => source.is_integer(symbols),
            Builtin::Address | Builtin::StrFromParts => true,
            Builtin::Cast => matches!(
                (
                    symbols.get_type(source).unqualified(),
                    symbols.get_type(target).unqualified()
                ),
                (CompileType::Base(_), CompileType::Base(_))
                    | (CompileType::Ref(_), CompileType::Ref(_))
            ),
            Builtin::Dealloc => match symbols.get_type(source).unqualified() {
                CompileType::Ref(reference) => {
                    reference.ownership
                        && reference.level == 1
                        && target.type_check(false, &reference.base, symbols)
                }
                _ => false,
            },
        };
        if !valid {
            return Self::invalid_builtin(config, definition.name, span);
        }
        if matches!(kind, Builtin::Alloc | Builtin::ZeroAlloc) {
            if kind == Builtin::Alloc && target.has_res(symbols) {
                config.submit_error(
                    CompileError::IllegalUse(IllegalUseError::ResourceAggregateUnsupported),
                    span,
                );
                return Self::Poison(span);
            }
            let size_ty = symbols.get_base(DataType::Integer, config.ptr_size * 8, false);
            args[0].check_constant_range(size_ty, config, symbols, span);
            if config.is_poisoned() {
                return Self::Poison(span);
            }
        }
        let result = match kind {
            Builtin::Abort | Builtin::Panic => unreachable!(),
            Builtin::IsDebug
            | Builtin::HostOs
            | Builtin::SourceLocation
            | Builtin::Todo
            | Builtin::Size
            | Builtin::BitAnd
            | Builtin::BitXor
            | Builtin::BitOr
            | Builtin::BitNot
            | Builtin::BitShl
            | Builtin::BitShr => unreachable!(),
            Builtin::StrLen => Some(symbols.get_base(DataType::Integer, 64, false)),
            Builtin::StrFromParts | Builtin::StrFirstByte => Some(target),
            Builtin::ConstCStr | Builtin::StrAsPtr => Some(
                symbols
                    .get_base(DataType::Integer, 8, true)
                    .make_ref(symbols, false),
            ),
            Builtin::Alloc | Builtin::ZeroAlloc => {
                let reference = crate::ast::types::RefType::new(target, 1, true).owned();
                let name = reference.format(symbols);
                Some(
                    symbols
                        .local_mut()
                        .types
                        .insert(name, CompileType::Ref(reference)),
                )
            }
            Builtin::Cast => Some(target.with_immutability(false, symbols)),
            Builtin::Address => Some(target.make_ref(symbols, true)),
            Builtin::Dealloc | Builtin::CtfePrint | Builtin::CtfePrintln => None,
        };
        let name = crate::ast::symbol_name::SymbolName::builtin(
            definition.name,
            &target.format(symbols),
            &source.format(symbols),
        );
        let index = symbols.local_mut().functions.insert(
            name.clone(),
            FuncSymbol {
                constant: false,
                span: span,
                name,
                params: std::iter::once((source, "input".into()))
                    .chain(extra_param)
                    .collect(),
                ret_type: result,
                generics: Vec::new(),
                generic_map: HashMap::new(),
                attributes: HashSet::from([FuncAttribute::Builtin(kind)]),
                exported: false,
            },
        );
        Self::FuncCallE(
            FuncCall {
                pipeline: false,
                callee: None,
                func: EnumBool::False(index),
                args,
            },
            span,
        )
    }

    fn invalid_builtin(config: &mut Config, name: &str, span: Span) -> Self {
        config.submit_error(
            CompileError::IllegalUse(IllegalUseError::InvalidBuiltinArgument { name: name.into() }),
            span,
        );
        Self::Poison(span)
    }
}

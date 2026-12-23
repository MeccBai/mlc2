use super::*;
use crate::ast::symbols::SymbolLookup;
use crate::ast::{
    builtins::{Builtin, BuiltinDefinition},
    linear::CompilerModel,
    symbols::PathSymbol,
    types::{CompileType, CompilerTypes, FunctionType, RefType, TypeContext, base_type::DataType},
};
use crate::parser::out::TempType;

pub(super) fn function_address(
    config: &mut Config,
    generics: Vec<Spanned<TempType>>,
    args: Vec<Spanned<TempExpr>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, EirError> {
    let [arg]: [_; 1] = args
        .try_into()
        .map_err(|_| illegal(config, IllegalUseError::ArgumentCountMismatch, span))?;
    let (TempExpr::Path(path), arg_span) = arg else {
        return Err(illegal(config, IllegalUseError::SymbolNotCallable, span));
    };
    let Some(PathSymbol::Function { mut index, generic }) =
        symbols.resolve_path(config, &path, context)
    else {
        return Err(illegal(
            config,
            IllegalUseError::SymbolNotCallable,
            arg_span,
        ));
    };
    let symbol = symbols.get_function(index, generic).clone();
    if symbol.constant {
        return Err(illegal(
            config,
            IllegalUseError::ConstantEvaluation {
                reason: "cannot take the address of a const function".into(),
            },
            arg_span,
        ));
    }
    if symbol.builtin().is_some() {
        return Err(illegal(
            config,
            IllegalUseError::UnsupportedSymbolValue,
            arg_span,
        ));
    }
    if generic {
        index = super::call::instantiate_explicit(config, index, generics, span, symbols, context)?;
    } else if !generics.is_empty() {
        return Err(illegal(config, IllegalUseError::GenericCountMismatch, span));
    }
    let signature = FunctionType::new(index, symbols.get_function_regular(index));
    let name = signature.format(symbols);
    let ty = symbols.insert_type(name, CompileType::Function(signature));
    Ok(ResolvedOperand::value(
        OperandSource::FunctionAddress {
            function: index,
            ty,
            span,
        },
        ty,
    ))
}

pub(super) fn resolve_builtin(
    config: &mut Config,
    index: Option<crate::ast::FuncIndex>,
    definition: &BuiltinDefinition,
    types: Vec<Spanned<TempType>>,
    args: Vec<Spanned<TempExpr>>,
    span: Span,
    symbols: &mut dyn Resolution,
    context: Option<&dyn StatementView>,
) -> Result<ResolvedOperand, EirError> {
    let kind = definition.kind;

    match invoke::form(kind, !types.is_empty()) {
        invoke::Form::Dispatch => {
            return super::dispatch::construct(config, kind, args, span, symbols, context);
        }
        invoke::Form::Invalid => {
            return Err(illegal(
                config,
                IllegalUseError::InvalidBuiltinArgument {
                    name: definition.name.into(),
                },
                span,
            ));
        }
        invoke::Form::Ordinary => {}
    }
    if definition.requires_unsafe {
        call::require_unsafe(config, symbols, context, definition.name, span)?;
    }
    let types = crate::ast::types::pack::resolve_list(
        config,
        types,
        symbols,
        context.map(|cx| cx as &dyn TypeContext),
    )
    .ok_or(EirError { span })?;
    if !invoke::accepts_types(definition, types.len()) {
        return Err(illegal(config, IllegalUseError::GenericCountMismatch, span));
    }
    let target = types.into_iter().next();
    if args.len() != definition.arguments {
        return Err(illegal(
            config,
            IllegalUseError::ArgumentCountMismatch,
            span,
        ));
    }
    let invalid = |config: &mut Config| {
        illegal(
            config,
            IllegalUseError::InvalidBuiltinArgument {
                name: definition.name.into(),
            },
            span,
        )
    };
    let str_type = symbols.local_type("str").expect("native str");
    let uintptr = symbols.get_base(
        DataType::Integer,
        config.target_layout().ptr_size * 8,
        false,
    );
    match kind {
        Builtin::IsDebug => return Ok(boolean_constant(!config.release_build(), span, symbols)),
        Builtin::HostOs => {
            let value = match mlc_manifest::System::host() {
                mlc_manifest::System::Windows => "0",
                mlc_manifest::System::Linux => "1",
                mlc_manifest::System::Macos => "2",
            };
            let ty = symbols
                .get_function_regular(
                    index.expect("host_os is resolved through the builtin module"),
                )
                .ret_type
                .expect("host_os returns an enum");
            return Ok(scalar_constant(
                ConstValue {
                    ty,
                    value: value.into(),
                },
                span,
            ));
        }
        Builtin::Size => {
            let target = target.expect("size type argument");
            if target.is_empty() || symbols.get_type(target).is_generic(symbols) {
                return Err(invalid(config));
            }
            let value = target.size(symbols).to_string();
            return Ok(scalar_constant(ConstValue { ty: uintptr, value }, span));
        }
        Builtin::SourceLocation => {
            return Ok(ResolvedOperand::string(
                str_type,
                location(config, span, true),
                span,
            ));
        }
        Builtin::Todo => {
            let ty = symbols.get_base(DataType::Integer, 32, true);
            let message = format!("{}: not implemented (todo)", location(config, span, false));
            return Ok(ResolvedOperand::value(
                OperandSource::Todo {
                    message,
                    result_type: Some(ty),
                    span,
                },
                ty,
            ));
        }
        _ => {}
    }
    let mut operands = args
        .into_iter()
        .map(|arg| {
            let at = arg.1;
            resolve(config, arg, symbols, context).map(|value| (value, at))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if kind == Builtin::Abort {
        operands.push((
            ResolvedOperand::string(str_type, location(config, span, true), span),
            span,
        ));
    }
    if operands.iter().any(|(value, _)| value.ty.is_empty()) {
        return Err(invalid(config));
    }
    if let Some(op) = kind.bit_operator() {
        return lowering::bit_operation(config, op, operands, span, &mut Lower(symbols), invalid);
    }

    if let Builtin::Atomic(op) = kind {
        let function = symbols.get_function_regular(index.expect("resolved atomic builtin"));
        let order = function.params.last().expect("atomic order parameter").0;
        return super::atomic::lower(config, op, order, operands, span, symbols);
    }
    let plan = invoke::plan::<CompilerTypes, CompilerModel>(
        &mut Host {
            config,
            symbols,
            first: &operands[0],
        },
        kind,
        target,
        operands.iter().map(|(v, _)| v.ty),
        operands[0].0.constant.is_some(),
        str_type,
        uintptr,
    )
    .map_err(|error| match error {
        invoke::Error::Invalid => invalid(config),
        invoke::Error::CountOverflow => EirError { span },
        invoke::Error::ResourceAggregate => {
            illegal(config, IllegalUseError::ResourceAggregateUnsupported, span)
        }
    })?;
    lowering::lower(
        config,
        &mut Lower(symbols),
        kind,
        plan,
        operands,
        span,
        TypeIndex::empty,
    )
}

use mlc_expression::builtin as lowering;
struct Lower<'a>(&'a mut dyn Resolution);
impl lowering::Host<CompilerModel> for Lower<'_> {
    fn symbols(&self) -> &(dyn SymbolLookup + '_) {
        self.0
    }
    fn bit_pattern(&mut self, ty: TypeIndex) -> TypeIndex {
        operator_type(&Operator::BitPattern, ty, self.0).ty
    }
    fn prepare(
        &mut self,
        config: &mut Config,
        value: ResolvedOperand,
        target: TypeIndex,
        span: Span,
    ) -> Result<OperandInput, EirError> {
        aggregate::prepare(config, value, target, span, self.0).map(|(input, _)| input)
    }
}
fn location(config: &dyn crate::ast::config::SourceContext, span: Span, display: bool) -> String {
    let fallback;
    let lines = if let Some(lines) = config.source_lines() {
        lines
    } else {
        let source = std::fs::read_to_string(config.current_file()).unwrap_or_default();
        fallback = crate::lexer::LineTable::new(&source);
        &fallback
    };
    let file = if display {
        crate::diagnostic::display_paths(config.current_file()).into_owned()
    } else {
        config.current_file().to_owned()
    };
    lines
        .span_start(span)
        .map(|p| format!("{file}:{}:{}", p.line, p.column))
        .unwrap_or(file)
}

use crate::ast::types::FunctionBinding;

use mlc_builtin::invoke;

struct Host<'a> {
    config: &'a mut Config,
    symbols: &'a mut dyn Resolution,
    first: &'a (ResolvedOperand, Span),
}
impl invoke::Host<CompilerTypes> for Host<'_> {
    fn types(&self) -> &dyn mlc_core::Lookup<CompilerTypes> {
        self.symbols
    }
    fn base(&self, kind: DataType, bits: usize, signed: bool) -> TypeIndex {
        self.symbols.get_base(kind, bits, signed)
    }
    fn reference(&mut self, ty: TypeIndex, mutable: bool) -> TypeIndex {
        ty.make_ref(self.symbols, mutable)
    }
    fn resource(&mut self, ty: TypeIndex) -> TypeIndex {
        let reference = RefType::new(ty, 1, true).owned();
        let name = reference.format(self.symbols);
        self.symbols.insert_type(name, CompileType::Ref(reference))
    }
    fn mutable_str(&mut self) -> TypeIndex {
        CompileType::mutable_str(self.symbols)
    }
    fn unqualified(&mut self, ty: TypeIndex) -> TypeIndex {
        ty.with_immutability(false, self.symbols)
    }
    fn compatible(&self, expected: TypeIndex, actual: TypeIndex, tolerant: bool) -> bool {
        expected.type_check(tolerant, &actual, self.symbols)
    }
    fn has_res(&self, ty: TypeIndex) -> bool {
        ty.has_res(self.symbols)
    }
    fn is_async(&self, ty: TypeIndex) -> bool {
        ty.is_async(self.symbols)
    }
    fn count_fits(&mut self, uintptr: TypeIndex) -> bool {
        lowering::inline_integer(&self.first.0, self.config, self.symbols).is_none_or(|n| {
            crate::constant_eval::check_integer_range(
                n,
                uintptr,
                self.config,
                self.symbols,
                self.first.1,
            )
        })
    }
}

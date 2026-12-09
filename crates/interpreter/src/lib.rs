use mlc_core::{
    ast::{
        self, FuncIndex,
        arena::InterfaceIndex,
        function::{FuncBody, Interface},
        linear::{ExprIdent, ExprInst},
        symbols::PackageSymbolTable,
    },
    diagnostic::ice::ice,
};

mod context;
use context::InterpreterContext;

pub struct Interpreter {
    context: InterpreterContext,
}

pub enum IntFunc<'a> {
    Function(&'a FuncBody),
    Interface(&'a Interface),
}

impl Interpreter {
    pub fn run(
        &mut self,
        func: IntFunc,
        module: &ast::AbstractSyntaxTree,
        symbols: &PackageSymbolTable,
        args: Vec<ExprIdent>,
    ) -> Result<Option<ExprIdent>, String> {
        let body = match match func {
            IntFunc::Function(body) => &body.eir,
            IntFunc::Interface(body) => &body.eir,
        } {
            Ok(body) => body,
            Err(_) => ice("Failed to resolve function body"),
        };

        let insts = body.get_instructions();

        insts.iter().for_each(|inst| match inst {
            ExprInst::Intrinsic {
                result_type,
                dst,
                op,
                args,
                span,
            } => todo!(),
            ExprInst::Todo {
                dst,
                message,
                result_type,
                span,
            } => todo!(),
            ExprInst::IndexBase {
                dst,
                source,
                through_ref,
            } => todo!(),
            ExprInst::IndexAddress {
                dst,
                pointer,
                owner,
                through_ref,
                index,
                span,
            } => todo!(),
            ExprInst::MemberAddress {
                dst,
                base,
                owner,
                through_ref,
                field,
                span,
            } => todo!(),
            ExprInst::DerefAddress { dst, source, span } => todo!(),
            ExprInst::Prepare {
                dst,
                source,
                target,
            } => todo!(),
            ExprInst::Read { dst, source } => todo!(),
            ExprInst::Copy { dst, source } => todo!(),
            ExprInst::Binary {
                dst,
                left,
                op,
                right,
            } => todo!(),
            ExprInst::Unary {
                dst,
                op,
                input,
                span,
            } => todo!(),
            ExprInst::EnumPayload { dst, source } => todo!(),
            ExprInst::RefOf {
                dst,
                place,
                mutable,
                span,
            } => todo!(),
            ExprInst::RefCopy {
                dst,
                source,
                mutable,
                span,
            } => todo!(),
            ExprInst::Move { dst, source, span } => todo!(),
            ExprInst::Call {
                result_type,
                dst,
                callee,
                args,
                pipeline,
                span,
            } => todo!(),
            ExprInst::FunctionAddress {
                dst,
                function,
                ty,
                span,
            } => todo!(),
            ExprInst::Initialize {
                dst,
                init,
                values,
                span,
            } => todo!(),
            ExprInst::InitializeUnion {
                dst,
                owner,
                tag,
                payload,
                span,
            } => todo!(),
            ExprInst::ShortCircuit {
                condition,
                when,
                target,
            } => todo!(),
        });

        todo!()
    }
}

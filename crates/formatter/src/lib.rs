//! Fixed-style, syntax-only formatting with import ordering. No symbol resolution.
mod error;
mod hints;
mod imports;
mod layout;
mod rename;
mod render;
pub use rename::RenamePlan;
mod separation;
mod wrap;

pub use error::{FormatError, FormatIssue};
use mlc_syntax::{lexer, parser};

// Anonymous functions are lifted before their enclosing declaration. They
// retain a body span but have no name token in the source.
fn lifted(item: &parser::TempGlobalStmt) -> bool {
    let name = match item {
        parser::TempGlobalStmt::Func(f) => f.symbol.name_span,
        parser::TempGlobalStmt::Interface(f) => f.symbol.name_span,
        parser::TempGlobalStmt::Unit(u) => u.name_span,
        _ => return false,
    };
    name.start == name.end
}

fn lexical_error(error: lexer::TokenError) -> FormatError {
    FormatError::Lexical(FormatIssue {
        message: error.message(),
        span: error.span,
    })
}

fn parse_source(
    source: &str,
) -> Result<
    (
        lexer::Lexed,
        parser::TempModule,
        parser::documentation::DocPool,
    ),
    FormatError,
> {
    let lexed = lexer::tokenize(source).map_err(lexical_error)?;
    let (module, docs, errors) = parser::parse_with_docs(&lexed.tokens, source.len());
    if !errors.is_empty() || module.is_none() {
        return Err(FormatError::Syntax(
            errors
                .iter()
                .map(|error| FormatIssue {
                    span: error.span().into_range(),
                    message: parser::diagnostic::message(error),
                })
                .collect(),
        ));
    }
    Ok((lexed, module.expect("checked module"), docs))
}

/// Format a complete translation unit. Invalid input never produces partial output.
pub fn format(source: &str) -> Result<String, FormatError> {
    let (lexed, mut module, docs) = parse_source(source)?;
    for (_, span) in &mut module {
        if let Some(id) = docs.id(*span) {
            span.start = docs.get(id).span.start;
        }
    }
    if let Some(sorted) = imports::sorted(source, &module) {
        return format(&sorted);
    }
    let mut output = render::render(source, &lexed, &module);
    if source.starts_with(lexer::UTF8_BOM) {
        output.insert(0, lexer::UTF8_BOM);
    }
    // After import ordering, rendering may change whitespace only. Guard against merging
    // operators, swallowing code into a line comment, or dropping punctuation.
    let checked = lexer::tokenize(&output).map_err(|_| FormatError::InvalidOutput)?;
    if !lexed
        .tokens
        .iter()
        .map(|(token, _)| token)
        .eq(checked.tokens.iter().map(|(token, _)| token))
        || !lexed
            .comments
            .iter()
            .map(|comment| &comment.text)
            .eq(checked.comments.iter().map(|comment| &comment.text))
    {
        return Err(FormatError::InvalidOutput);
    }
    Ok(output)
}

#[cfg(test)]
mod tests;

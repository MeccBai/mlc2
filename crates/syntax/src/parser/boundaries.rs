//! Find declaration boundaries in the gaps between lexer-indexed blocks.
//! A block can be a prefix, expression or handler. Only split when the
//! following token can start an independent declaration.
use crate::lexer::{SpannedToken, TokenPack, token::Token};
use std::ops::Range;

fn starts_declaration(token: &TokenPack) -> bool {
    use Token::*;
    matches!(
        token,
        TokenPack::Ident(_)
            | TokenPack::KeyWord(
                Doc | AttributeStart
                    | Public
                    | Api
                    | Export
                    | Import
                    | Using
                    | Global
                    | ResourcePolicy
                    | Generic
                    | Enum
                    | Impl
                    | Unit
                    | Union
                    | Constant
                    | Function
                    | Macro
            )
    )
}

pub(super) fn cut_points(tokens: &[SpannedToken], blocks: &[Range<usize>]) -> Vec<usize> {
    use Token::*;
    use TokenPack::KeyWord;

    let mut cuts = Vec::with_capacity(blocks.len());
    let mut blocks = blocks.iter();
    let mut closes = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        let boundary = match &tokens[i].0 {
            KeyWord(LBrace) => {
                let Some(block) = blocks.next() else {
                    return Vec::new();
                };
                let prefix = i > 0 && matches!(tokens[i - 1].0, KeyWord(Doc | Override));
                i = block.end;
                !prefix
            }
            KeyWord(RBrace) => return Vec::new(),
            token => {
                i += 1;
                match token {
                    KeyWord(LParen) => closes.push(RParen),
                    KeyWord(LeftBracket) => closes.push(RightBracket),
                    KeyWord(AttributeStart) => closes.push(AttributeEnd),
                    KeyWord(end @ (RParen | RightBracket | AttributeEnd)) => {
                        if closes.pop().as_ref() != Some(end) {
                            return Vec::new();
                        }
                    }
                    _ => {}
                }
                matches!(token, KeyWord(Semicolon))
            }
        };
        if boundary && closes.is_empty() && i < tokens.len() && starts_declaration(&tokens[i].0) {
            cuts.push(i);
        }
    }
    if !closes.is_empty() {
        return Vec::new();
    }
    cuts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lexer::tokenize;

    #[test]
    fn keeps_prefixes_handlers_and_initializers_with_their_declarations() {
        let parts = [
            "import std;",
            "using _ = {std::Option, std::Result};",
            "unit Point { pub x:i32; };",
            "global val zero = Point{0};",
            "global val sum = f(Point{0}, Point{1});",
            r#"doc { summary: "hello" } #[os(windows)]# export func f(){}"#,
            "export const func g(n:i32)->i32 check n>0 override {} {return n;}",
            "macro func h!() check true override {} {}",
            "impl Point { func get(self)->i32 {return self->x;} }",
            "enum E { A, B }",
            "unit F;",
        ];
        let source = parts.join("\n");
        let lexed = tokenize(&source).unwrap();
        let cuts = cut_points(&lexed.tokens, &lexed.blocks);
        let starts: Vec<_> = cuts.iter().map(|&i| lexed.tokens[i].1.start).collect();
        let expected: Vec<_> = source.match_indices('\n').map(|(i, _)| i + 1).collect();
        assert_eq!(starts, expected);
    }

    #[test]
    fn incomplete_delimiters_keep_the_whole_file_together() {
        for suffix in ["func x(){", "}", "func f(", "func f([)]", "#[os(x)"] {
            let lexed = tokenize(&format!("func a(){{}} func b(){{}} {suffix}")).unwrap();
            assert!(cut_points(&lexed.tokens, &lexed.blocks).is_empty());
        }
    }
}

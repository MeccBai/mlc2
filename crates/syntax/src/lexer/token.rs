use logos::Logos;
mod display;

#[derive(Logos, Debug, PartialEq, Clone)]
#[logos(skip r"[ \t\r\n\f]+")]
pub enum Token {
    #[token("doc")]
    Doc,
    #[token("macro")]
    Macro,
    #[token("static")]
    Static,
    #[token("interface")]
    Interface,
    #[token("pre")]
    Pre,
    #[token("check")]
    Check,
    #[token("override")]
    Override,
    #[token("union")]
    Union,
    #[regex(r"//[^\r\n]*", allow_greedy = true)]
    SingleLineComment,

    #[regex(r"/\*([^*]|\*[^/])*\*/")]
    MultiLineComment,

    #[regex(
        r"[0-9]*\.[0-9]+([eE][-+]?[0-9]+)?|[0-9]+\.[0-9]*([eE][-+]?[0-9]+)?|[0-9]+[eE][-+]?[0-9]+"
    )]
    FloatLiteral,

    // Consume the whole candidate so a bad digit cannot start a second token.
    #[regex(r"0[xXbBoO][a-zA-Z0-9_]*")]
    #[regex(r"[0-9][0-9_]*")]
    IntLiteral,

    #[regex(r#""([^"\\]|\\.)*""#)]
    StringLiteral,

    #[token("#[")]
    AttributeStart,
    #[token("]#")]
    AttributeEnd,
    /// Synthetic token for an opaque, balanced Driver attribute payload.
    AttributeArgs,
    #[token("#")]
    Hash,
    #[token("|")]
    Pipe,
    #[token("::")]
    ColonColon,
    #[token("==")]
    Equal,
    #[token("!=")]
    NotEqual,
    #[token(">")]
    RAngle,
    #[token("<")]
    LAngle,
    #[token(">=")]
    GreaterOrEqual,
    #[token("<=")]
    LessOrEqual,
    #[token("&&")]
    LogicalAnd,
    #[token("||")]
    LogicalOr,
    #[token("=>")]
    FatArrow,

    #[token("(")]
    LParen,
    #[token(")")]
    RParen,
    #[token("{")]
    LBrace,
    #[token("}")]
    RBrace,
    #[token(";")]
    Semicolon,
    #[token("=")]
    Assign,
    #[token("@")]
    AddressOf,
    #[token("$")]
    Dereference,
    #[token("'")]
    Association,
    #[token("?")]
    Question,
    #[token("[")]
    LeftBracket,
    #[token("]")]
    RightBracket,

    #[token("->")]
    Arrow,
    #[token(".")]
    Dot,
    #[token(",")]
    Comma,
    #[token(":")]
    Colon,

    #[token("!")]
    LogicalNot,
    #[token("+")]
    Plus,
    #[token("+=")]
    AddAssign,
    #[token("-=")]
    SubAssign,
    #[token("*=")]
    MulAssign,
    #[token("/=")]
    DivAssign,
    #[token("%=")]
    RemAssign,
    #[token("-")]
    Minus,
    #[token("*")]
    Multi,
    #[token("/")]
    Div,
    #[token("%")]
    Mod,

    #[token("func")]
    Function,
    #[token("var")]
    Variable,
    #[token("val")]
    Value,
    #[token("const")]
    Constant,
    #[token("mut")]
    Mut,
    #[token("res")]
    Resource,
    #[token("resource")]
    ResourcePolicy,
    #[token("impl")]
    Impl,
    #[token("unit")]
    Unit,
    #[token("using")]
    Using,
    #[token("generic")]
    Generic,
    #[token("enum")]
    Enum,
    #[token("...")]
    VarList,

    #[token("import")]
    Import,
    #[token("export")]
    Export,
    #[token("pub")]
    Public,
    #[token("global")]
    Global,
    #[token("api")]
    Api, //Export and Public

    #[token("in")]
    In,
    #[token("true")]
    True,
    #[token("false")]
    False,
    #[token("if")]
    If,
    #[token("else")]
    Else,
    #[token("while")]
    While,
    #[token("for")]
    For,
    #[token("break")]
    Break,
    #[token("continue")]
    Continue,
    #[token("match")]
    Match,
    #[token("return")]
    Return,
    #[token("null")]
    Null,
    #[token("anonymous")]
    Anonymous,
    #[token("env")]
    Environment,

    #[token("_", priority = 3)]
    Default,

    #[regex("[a-zA-Z_][a-zA-Z0-9_]*")]
    Ident,
}

impl Token {
    pub fn is_operator(&self) -> bool {
        matches!(
            self,
            Token::Assign
                | Token::AddAssign
                | Token::SubAssign
                | Token::MulAssign
                | Token::DivAssign
                | Token::RemAssign
                | Token::AddressOf
                | Token::Dereference
                | Token::Association
                | Token::Pipe
                | Token::Question
                | Token::Arrow
                | Token::Dot
                | Token::Comma
                | Token::Colon
                | Token::ColonColon
                | Token::Plus
                | Token::Minus
                | Token::Multi
                | Token::Div
                | Token::Mod
                | Token::Equal
                | Token::NotEqual
                | Token::RAngle
                | Token::LAngle
                | Token::GreaterOrEqual
                | Token::LessOrEqual
                | Token::LogicalAnd
                | Token::LogicalOr
                | Token::LogicalNot
        )
    }

    pub fn is_sub_scope_start(&self) -> bool {
        matches!(
            self,
            Token::If | Token::Else | Token::While | Token::For | Token::LBrace
        )
    }

    pub fn is_data(&self) -> bool {
        matches!(
            self,
            Token::IntLiteral
                | Token::FloatLiteral
                | Token::StringLiteral
                | Token::True
                | Token::False
                | Token::Null
        )
    }

    pub fn is_comment(&self) -> bool {
        matches!(self, Self::SingleLineComment | Self::MultiLineComment)
    }
}

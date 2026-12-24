use mlc_syntax::{
    language::ValueType,
    lexer::{self, TokenPack, token::Token},
    parser::out::*,
};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
enum Case {
    Snake,
    Pascal,
    Upper,
    Keep,
}

#[derive(Default)]
pub struct RenamePlan {
    names: BTreeMap<String, Vec<String>>,
}

impl RenamePlan {
    fn add(&mut self, name: &str, case: Case) {
        if !name.starts_with('$') && name != "..." {
            let next = normalize(name, case);
            let names = self.names.entry(name.into()).or_default();
            if !names.contains(&next) {
                names.push(next);
            }
        }
    }

    pub fn collect(&mut self, source: &str) -> Result<(), crate::FormatError> {
        let (lexed, module, _) = crate::parse_source(source)?;
        for (item, span) in module {
            match item {
                TempGlobalStmt::Unit(unit) => {
                    self.add(
                        &unit.name,
                        if unit.attributes.iter().any(|a| a == "c_abi") {
                            Case::Keep
                        } else {
                            Case::Pascal
                        },
                    );
                    self.generics(&unit.generics);
                    for member in &unit.members {
                        self.add(
                            &member.name,
                            if unit.attributes.iter().any(|a| a == "c_abi") {
                                Case::Keep
                            } else {
                                Case::Snake
                            },
                        );
                    }
                }
                TempGlobalStmt::Enum(e) => {
                    self.add(&e.name, Case::Pascal);
                    for (name, _) in &e.variants {
                        self.add(name, Case::Pascal);
                    }
                }
                TempGlobalStmt::Generic(g) => {
                    self.add(&g.name, Case::Pascal);
                    self.generics(&g.parameters);
                    g.visit_interfaces(|_, params, items| {
                        self.generics(params);
                        for (r, _) in items {
                            match r {
                                TempConstraints::Interface(i) => self.interface(i),
                                TempConstraints::Using(name) | TempConstraints::Alias(name, _) => {
                                    self.add(name, Case::Pascal)
                                }
                                _ => {}
                            }
                        }
                    });
                }
                TempGlobalStmt::DriverAttribute(_) | TempGlobalStmt::Inject(_) => {}
                TempGlobalStmt::Func(f) | TempGlobalStmt::Driver(f) => {
                    self.add(
                        &f.symbol.name,
                        if f.symbol.attributes.iter().any(|a| a == "c_abi") {
                            Case::Keep
                        } else {
                            Case::Snake
                        },
                    );
                    self.generics(&f.symbol.generics);
                    self.params(&f.symbol.params);
                    if let Some(body) = &f.body {
                        self.scope(body);
                    }
                }
                TempGlobalStmt::Interface(i) => {
                    self.interface(&i.symbol);
                    if let Some(body) = &i.body {
                        self.scope(body);
                    }
                }
                TempGlobalStmt::MacroFunc(m) => {
                    self.add(&m.name, Case::Snake);
                    if let Some(receiver) = &m.receiver {
                        self.add(&receiver.type_parameter, Case::Pascal);
                    }
                    self.generics(&m.generics);
                    self.params(&m.params);
                    if let Some(check) = &m.pre {
                        if let Some(v) = &check.binding {
                            self.variable(v);
                        }
                        if let Some(block) = &check.handler {
                            self.scope(block);
                        }
                    }
                    self.scope(&m.body);
                }
                TempGlobalStmt::MacroBinding(b) => self.interface(&b.symbol),
                TempGlobalStmt::MacroUnit(u) => {
                    self.add(&u.name, Case::Pascal);
                    for (b, _) in &u.bindings {
                        self.interface(&b.symbol);
                    }
                }
                TempGlobalStmt::Using(u) => {
                    // Aliases can target either types or callables.
                    self.add(
                        &u.name,
                        if u.name.starts_with(|c: char| c.is_ascii_uppercase()) {
                            Case::Pascal
                        } else {
                            Case::Snake
                        },
                    );
                }
                TempGlobalStmt::Variable(v) => self.variable(&v),
                TempGlobalStmt::Import(_) => {
                    // Import paths identify files and installed modules.
                    let start = lexed
                        .tokens
                        .partition_point(|(_, token)| token.start < span.start);
                    let end = lexed
                        .tokens
                        .partition_point(|(_, token)| token.end <= span.end);
                    for (token, _) in &lexed.tokens[start..end] {
                        if let TokenPack::Ident(name) = token {
                            self.add(name, Case::Keep);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<(), String> {
        let mut destinations = BTreeMap::new();
        for (name, targets) in &self.names {
            let [target] = targets.as_slice() else {
                return Err(format!(
                    "Cannot rename {name}: declarations with this spelling use different naming conventions"
                ));
            };
            let mut tokens = Token::lexer(target);
            if !matches!(tokens.next(), Some(Ok(Token::Ident))) || tokens.next().is_some() {
                return Err(format!("Cannot rename {name} to reserved name {target}"));
            }
            if let Some(previous) = destinations.insert(target, name) {
                return Err(format!(
                    "Cannot rename {previous} and {name} to the same name {target}"
                ));
            }
        }
        Ok(())
    }

    pub fn rewrite(&self, source: &str) -> Result<String, crate::FormatError> {
        let lexed = lexer::tokenize(source).map_err(crate::lexical_error)?;
        let mut result = String::with_capacity(source.len());
        let mut end = 0;
        let mut attribute = false;
        for (token, span) in lexed.tokens {
            match token {
                TokenPack::KeyWord(Token::AttributeStart) => attribute = true,
                TokenPack::KeyWord(Token::AttributeEnd) => attribute = false,
                TokenPack::Ident(name) if !attribute => {
                    if let Some(targets) = self.names.get(&name)
                        && let [target] = targets.as_slice()
                        && target != &name
                    {
                        result.push_str(&source[end..span.start]);
                        result.push_str(target);
                        end = span.end;
                    }
                }
                _ => (),
            }
        }
        result.push_str(&source[end..]);
        crate::format(&result)
    }

    fn generics(&mut self, generics: &[TempGenericParam]) {
        for g in generics {
            self.add(
                &g.name,
                if g.const_type.is_some() {
                    Case::Upper
                } else {
                    Case::Pascal
                },
            );
        }
    }
    fn params(&mut self, params: &[TempParam]) {
        for p in params {
            self.add(&p.name, Case::Snake);
        }
    }
    fn interface(&mut self, symbol: &TempInterfaceSymbol) {
        self.add(&symbol.name, Case::Snake);
        self.params(&symbol.params);
        self.generics(&symbol.generics);
    }
    fn variable(&mut self, var: &TempVar) {
        self.add(
            &var.name,
            if var.value_type == ValueType::Constant {
                Case::Upper
            } else {
                Case::Snake
            },
        );
    }
    fn scope(&mut self, scope: &TempScope) {
        for (stmt, _) in &scope.statements {
            match stmt {
                TempStmt::Variable(v) => self.variable(v),
                TempStmt::Precheck { check, .. } => {
                    if let Some(v) = &check.binding {
                        self.variable(v);
                    }
                    if let Some(block) = &check.handler {
                        self.scope(block);
                    }
                }
                TempStmt::For { binding, scope, .. }
                | TempStmt::MacroFor { binding, scope, .. } => {
                    self.add(&binding.0, Case::Snake);
                    self.scope(scope);
                }
                TempStmt::Anonymous(scope) | TempStmt::While { scope, .. } => self.scope(scope),
                TempStmt::Environment { bindings, scope } => {
                    for b in bindings {
                        self.add(&b.name, Case::Snake);
                    }
                    self.scope(scope);
                }
                TempStmt::If {
                    then_scope,
                    else_scope,
                    ..
                }
                | TempStmt::StaticIf {
                    then_scope,
                    else_scope,
                    ..
                } => {
                    self.scope(then_scope);
                    if let Some(scope) = else_scope {
                        self.scope(scope);
                    }
                }
                TempStmt::Match { branches, .. } | TempStmt::StaticMatch { branches, .. } => {
                    for (_, scope) in branches {
                        self.scope(scope);
                    }
                }
                TempStmt::VariantMatch {
                    binding, branches, ..
                } => {
                    self.add(&binding.0, Case::Snake);
                    for (_, scope) in branches {
                        self.scope(scope);
                    }
                }
                TempStmt::MacroSelect {
                    cases, fallback, ..
                } => {
                    for (_, scope) in cases {
                        self.scope(scope);
                    }
                    self.scope(fallback);
                }
                TempStmt::MacroContain {
                    then_scope,
                    else_scope,
                    ..
                } => {
                    self.scope(then_scope);
                    self.scope(else_scope);
                }
                _ => (),
            }
        }
    }
}

use mlc_syntax::lexer::Logos;

fn normalize(name: &str, case: Case) -> String {
    let mut current = spell(name, case);
    if matches!(case, Case::Pascal) {
        loop {
            let next = spell(&current, case);
            if next == current {
                break;
            }
            current = next;
        }
    }
    current
}

fn spell(name: &str, case: Case) -> String {
    if matches!(case, Case::Keep) {
        return name.into();
    }
    let bytes = name.as_bytes();
    let prefix = bytes.iter().take_while(|&&b| b == b'_').count();
    let mut output = name[..prefix].to_owned();
    let mut start = prefix;
    for i in prefix..=bytes.len() {
        let boundary = i == bytes.len()
            || bytes[i] == b'_'
            || (i > start
                && bytes[i].is_ascii_uppercase()
                && (bytes[i - 1].is_ascii_lowercase()
                    || bytes[i - 1].is_ascii_digit()
                    || bytes.get(i + 1).is_some_and(u8::is_ascii_lowercase)));
        if !boundary {
            continue;
        }
        if start < i {
            let word = &name[start..i];
            match case {
                Case::Pascal => {
                    output.push((bytes[start] as char).to_ascii_uppercase());
                    output.push_str(&word[1..].to_ascii_lowercase());
                }
                Case::Snake | Case::Upper => {
                    if output.len() > prefix {
                        output.push('_');
                    }
                    output.push_str(&if matches!(case, Case::Upper) {
                        word.to_ascii_uppercase()
                    } else {
                        word.to_ascii_lowercase()
                    });
                }
                Case::Keep => unreachable!(),
            }
        }
        start = i + usize::from(bytes.get(i) == Some(&b'_'));
    }
    output
}

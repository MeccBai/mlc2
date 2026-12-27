//! Encode a declaration from the frozen, target-filtered Syntax IR. Fields
//! follow std::reflection in declaration order, without any native pointers.
use mlc_semantic::ast::symbols::UsingTable;
use mlc_syntax::{
    ValueType,
    lexer::tokenize,
    parser::out::{TempGlobalStmt as Item, *},
};

pub fn reflect(
    module: &TempModule,
    source: &str,
    module_name: &str,
    name: &str,
    driver: &str,
    expected: &str,
    usings: &UsingTable,
) -> Result<Vec<u8>, String> {
    let mut writer = Writer {
        module,
        source,
        owner: module_name,
        driver,
        usings,
        bytes: vec![],
    };
    let mut matched = None;
    let mut macro_name = false;
    for (item, span) in module {
        let (id, kind) = match item {
            Item::Enum(e) => (&e.name, "Enum"),
            Item::Unit(u) => (
                &u.name,
                if u.resource.is_some() {
                    "Resource"
                } else if u.is_union {
                    "Union"
                } else {
                    "Unit"
                },
            ),
            Item::Generic(g) => (&g.name, "Generic"),
            Item::Variable(v) => (&v.name, "Global"),
            Item::Using(u) => (&u.name, "Using"),
            Item::Func(f) => (&f.symbol.name, "Function"),
            Item::Interface(i) => {
                let method = writer.method_name(&i.symbol);
                if method != name && i.symbol.name != name {
                    continue;
                }
                if expected != "Interface" {
                    continue;
                }
                (&i.symbol.name, "Interface")
            }
            Item::MacroFunc(f) => {
                macro_name |= f.name == name;
                continue;
            }
            Item::MacroBinding(b) => {
                macro_name |= b.symbol.name == name;
                continue;
            }
            Item::MacroUnit(u) => {
                macro_name |= u.name == name;
                continue;
            }
            _ => continue,
        };
        if kind != "Interface" && id != name {
            continue;
        }
        if kind != expected {
            continue;
        }
        if matched.replace((item, *span)).is_some() {
            return Err(format!("Ambiguous {expected} declaration {name}"));
        }
    }
    let Some((item, span)) = matched else {
        if macro_name {
            return Err(format!("Cannot reflect macro {name}"));
        }
        return Err(format!(
            "code_of requires a {expected} declaration named {name} in the current file"
        ));
    };
    writer.declaration(item, span)?;
    Ok(writer.bytes)
}

struct Writer<'a> {
    module: &'a TempModule,
    source: &'a str,
    owner: &'a str,
    driver: &'a str,
    usings: &'a UsingTable,
    bytes: Vec<u8>,
}

fn exported(v: TempVisibility) -> bool {
    matches!(v, TempVisibility::Export | TempVisibility::Api)
}

impl Writer<'_> {
    fn count(&mut self, n: usize) {
        self.bytes.extend_from_slice(&(n as u64).to_le_bytes())
    }
    fn text(&mut self, s: &str) {
        self.count(s.len());
        self.bytes.extend_from_slice(s.as_bytes())
    }
    fn flag(&mut self, b: bool) {
        self.bytes.push(b as u8)
    }
    fn named(&mut self, name: &str, exported: bool) {
        self.text(name);
        self.text(&format!("{}::{name}", self.owner));
        self.flag(exported);
    }
    fn path(&self, path: &TempPath) -> String {
        let raw = path.segments.join("::");
        if path.segments.len() != 1 {
            return self.usings.get(&raw).cloned().unwrap_or(raw);
        }
        let full = format!("{}::{raw}", self.owner);
        if let Some(target) = self.usings.get(&full) {
            return target.clone();
        }
        if self.module.iter().any(|(x, _)| match x {
            Item::Unit(u) => u.name == raw,
            Item::Enum(e) => e.name == raw,
            Item::Generic(g) => g.name == raw,
            Item::Func(f) => f.symbol.name == raw,
            _ => false,
        }) {
            full
        } else {
            raw
        }
    }
    fn path_with_args(&self, path: &TempPath, args: &[Spanned<TempType>]) -> String {
        let base = self.path(path);
        if args.is_empty() {
            base
        } else {
            format!("{base}<{}>", self.types(args))
        }
    }
    fn types(&self, args: &[Spanned<TempType>]) -> String {
        args.iter()
            .map(|a| self.ty(&a.0))
            .collect::<Vec<_>>()
            .join(", ")
    }
    fn ty(&self, ty: &TempType) -> String {
        match ty {
            TempType::Path(p) => self.path(p),
            TempType::Generic { base, args } => self.path_with_args(base, args),
            TempType::Array { element, length } => format!("[{}:{length}]", self.ty(&element.0)),
            TempType::MetaArray { element, length } => {
                format!("[{}:{}]", self.ty(&element.0), length.0.dump())
            }
            TempType::Resource { inner } => match &inner.0 {
                TempType::Generic { base, args } => {
                    format!("res<{}, {}>", self.path(base), self.types(args))
                }
                t => format!("res<{}>", self.ty(t)),
            },
            TempType::Projection(owner, name) => format!("{}::{name}", self.ty(&owner.0)),
            TempType::Associated(slot, inner) => {
                format!("{}{}", TempType::slot_prefix(*slot), self.ty(&inner.0))
            }
            TempType::Reference { inner, mutable } => format!(
                "${}{}",
                if *mutable { "mut " } else { "" },
                self.ty(&inner.0)
            ),
            TempType::Function {
                params,
                returns,
                variadic, ..
            } => {
                let mut p = self.types(params);
                if *variadic {
                    if !p.is_empty() {
                        p.push_str(", ")
                    }
                    p.push_str("...")
                }
                let r = returns
                    .as_ref()
                    .map(|r| format!(" -> {}", self.ty(&r.0)))
                    .unwrap_or_default();
                format!("func({p}){r}")
            }
            _ => ty.dump(),
        }
    }
    fn optional(&mut self, ty: &Option<Spanned<TempType>>) {
        self.text(&ty.as_ref().map(|t| self.ty(&t.0)).unwrap_or_default())
    }
    fn attrs(&mut self, attrs: &[String]) {
        let visible = attrs
            .iter()
            .filter_map(|a| {
                let (name, args) = a
                    .split_once('(')
                    .map(|(n, v)| (n, v.strip_suffix(')').unwrap_or(v)))
                    .unwrap_or((a, ""));
                if let Some((owner, _)) = name.split_once("::")
                    && owner != self.driver
                {
                    return None;
                }
                Some((name, args))
            })
            .collect::<Vec<_>>();
        self.count(visible.len());
        for (name, args) in visible {
            self.text(name);
            self.text(args)
        }
    }
    fn generics(&mut self, args: &[TempGenericParam]) {
        self.count(args.len());
        for arg in args {
            self.text(&arg.name);
            self.text(
                &arg.constraint
                    .as_ref()
                    .map(|p| {
                        let slot = arg
                            .receiver_slot
                            .map(TempType::slot_prefix)
                            .unwrap_or_default();
                        format!("{slot}{}", self.path_with_args(&p.0, &arg.constraint_args))
                    })
                    .unwrap_or_default(),
            );
            self.optional(&arg.const_type);
            self.flag(arg.argument_owner.is_some());
        }
    }
    fn params(&mut self, params: &[TempParam]) {
        self.count(params.len());
        for p in params {
            self.text(&p.name);
            self.optional(&p.ty);
            self.attrs(&p.attributes);
            self.flag(p.environment)
        }
    }
    fn method_name(&self, s: &TempInterfaceSymbol) -> String {
        match &s.owner {
            Some((p, _)) => format!("{}::{}", p.segments.join("::"), s.name),
            None => s.name.clone(),
        }
    }
    fn interface(&mut self, s: &TempInterfaceSymbol, body: Option<Span>) -> Result<(), String> {
        let owner = s
            .owner
            .as_ref()
            .map(|p| self.path_with_args(&p.0, &s.owner_args))
            .unwrap_or_default();
        self.text(&owner);
        self.text(&s.name);
        self.text(&format!(
            "{}::{}",
            if owner.is_empty() { self.owner } else { &owner },
            s.name
        ));
        self.flag(matches!(
            s.visibility,
            TempVisibility::Public | TempVisibility::Api
        ));
        self.flag(exported(s.visibility));
        self.flag(false);
        self.generics(&s.generics);
        self.params(&s.params);
        self.optional(&s.return_type);
        self.flag(s.receiver.present());
        self.flag(s.receiver.mutable());
        self.flag(s.receiver.owned());
        self.attrs(&s.attributes);
        self.body(body)
    }
    fn body(&mut self, span: Option<Span>) -> Result<(), String> {
        let Some(span) = span else {
            self.text("");
            return Ok(());
        };
        let body = self.tokens(span, true)?;
        self.text(&body);
        Ok(())
    }
    fn tokens(&self, span: Span, body: bool) -> Result<String, String> {
        use mlc_syntax::lexer::TokenPack;
        let source = self
            .source
            .get(span.start..span.end)
            .ok_or("Invalid reflection source range")?;
        let lexed = tokenize(source).map_err(|e| e.message())?;
        let tokens = lexed
            .tokens
            .iter()
            .map(|(_, s)| &source[s.start..s.end])
            .collect::<Vec<_>>();
        // Find the outer scope from the closing brace, ignoring braces inside
        // strings and attribute payloads. Do not expose foreign attributes.
        // Attribute payloads are opaque, even if their contents are exactly
        // one punctuation token (such as a closing brace).
        let syntax = |i: usize| match lexed.tokens[i].0 {
            TokenPack::Data { .. } => "",
            _ => tokens[i],
        };
        let start = if body {
            let mut depth = 0;
            let mut start = None;
            for i in (0..tokens.len()).rev() {
                match syntax(i) {
                    "}" => depth += 1,
                    "{" => {
                        depth -= 1;
                        if depth == 0 {
                            start = Some(i);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            start.ok_or("Missing reflected function body")?
        } else {
            0
        };
        let mut out = Vec::new();
        let mut i = start;
        while i < tokens.len() {
            if syntax(i) != "#[" {
                out.push(tokens[i]);
                i += 1;
                continue;
            }
            i += 1;
            let mut group = Vec::new();
            while i < tokens.len() && syntax(i) != "]#" {
                let first = i;
                let mut nested = 0;
                while i < tokens.len() {
                    match syntax(i) {
                        "," | "]#" if nested == 0 => break,
                        "(" => nested += 1,
                        ")" => nested -= 1,
                        _ => {}
                    }
                    i += 1
                }
                if tokens.get(first + 1) != Some(&"::") || tokens[first] == self.driver {
                    if !group.is_empty() {
                        group.push(",")
                    }
                    group.extend_from_slice(&tokens[first..i]);
                }
                if tokens.get(i) == Some(&",") {
                    i += 1
                }
            }
            if !group.is_empty() {
                out.push("#[");
                out.extend(group);
                out.push("]#")
            }
            i += 1;
        }
        Ok(out.join(" "))
    }
    fn declaration(&mut self, item: &Item, span: Span) -> Result<(), String> {
        match item {
            Item::Enum(e) => {
                self.named(&e.name, exported(e.visibility));
                self.optional(&e.underlying);
                self.count(e.variants.len());
                for (i, (name, _)) in e.variants.iter().enumerate() {
                    self.text(name);
                    let value = match e.values.get(i) {
                        Some(Some((_, s))) => self.tokens(*s, false)?,
                        _ => String::new(),
                    };
                    self.text(&value);
                    self.attrs(
                        e.variant_attributes
                            .get(i)
                            .map(Vec::as_slice)
                            .unwrap_or_default(),
                    );
                }
                self.attrs(&e.attributes)
            }
            Item::Unit(u) => {
                self.named(&u.name, exported(u.visibility));
                self.generics(&u.generics);
                if let Some(r) = &u.resource {
                    self.text(&self.ty(&u.members[0].ty.0));
                    self.text(
                        &r.null
                            .0
                            .map(|n| n.to_string())
                            .unwrap_or_else(|| "null".into()),
                    );
                    self.text(&self.path_with_args(&r.release.0, &r.arguments));
                    self.text(match r.ffi {
                        FfiPolicy::Deny => "false",
                        FfiPolicy::Allow => "true",
                        FfiPolicy::Only => "only",
                    });
                    self.flag(r.no_send);
                } else {
                    self.count(u.members.len());
                    for m in &u.members {
                        if !u.is_union {
                            self.text(&m.name)
                        }
                        self.text(&self.ty(&m.ty.0));
                        if !u.is_union {
                            self.flag(m.public);
                            self.attrs(&m.attributes)
                        }
                    }
                }
                self.attrs(&u.attributes)
            }
            Item::Func(f) => {
                let s = &f.symbol;
                self.named(&s.name, exported(s.visibility));
                self.flag(s.constant);
                self.generics(&s.generics);
                self.params(&s.params);
                self.optional(&s.return_type);
                self.attrs(&s.attributes);
                self.body(f.body.as_ref().map(|_| span))?;
            }
            Item::Interface(i) => self.interface(&i.symbol, i.body.as_ref().map(|_| span))?,
            Item::Using(u) => {
                self.named(&u.name, exported(u.visibility));
                self.text(&self.ty(&u.target.0));
                self.flag(u.macro_target);
                self.attrs(&u.attributes)
            }
            Item::Variable(v) => {
                self.named(&v.name, v.exported);
                self.flag(v.value_type == ValueType::Constant);
                self.optional(&v.ty);
                let init = self.tokens(v.initializer.1, false)?;
                self.text(&init);
                self.attrs(&v.attributes)
            }
            Item::Generic(g) => {
                self.named(&g.name, exported(g.visibility));
                self.generics(&g.parameters);
                let types: Vec<_> = g
                    .requirements
                    .iter()
                    .filter(|(r, _)| !matches!(r, TempConstraints::Interface(_)))
                    .collect();
                // Preserve grouping and disjunctions in one entry of Generic.types.
                // Use the same attribute filtering as reflected method bodies.
                self.count(types.len() + usize::from(g.expression.is_some()));
                if let Some((_, span)) = &g.expression {
                    self.text(&self.tokens(*span, false)?);
                }
                for (r, _) in types {
                    let text = match r {
                        TempConstraints::Type { path, argument } => {
                            let mut ty = self.path(path);
                            if let Some(arg) = argument {
                                ty.push_str(&format!("<{arg}>"))
                            }
                            ty
                        }
                        TempConstraints::Using(name) => format!("using {name}"),
                        TempConstraints::Alias(name, target) => {
                            format!("using {name} = {}", self.ty(&target.0))
                        }
                        TempConstraints::Assert(pair) => format!(
                            "generic_assert({}, {})",
                            self.ty(&pair.0.0),
                            self.ty(&pair.1.0)
                        ),
                        TempConstraints::Interface(_) => unreachable!(),
                    };
                    self.text(&text);
                }
                let mut methods = Vec::new();
                g.visit_interfaces(|_, _, requirements| {
                    for (r, _) in requirements {
                        if let TempConstraints::Interface(method) = r {
                            methods.push(method);
                        }
                    }
                });
                self.count(methods.len());
                for method in methods {
                    self.interface(method, None)?
                }
                self.attrs(&g.attributes)
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(source: &str) -> TempModule {
        let lexed = tokenize(source).unwrap();
        let (items, errors) = mlc_syntax::parser::parse(&lexed.tokens, source.len());
        assert!(errors.is_empty(), "{errors:?}");
        items.unwrap()
    }

    #[test]
    fn generic_wire_keeps_alternatives_and_filters_nested_attributes() {
        let source = r#"generic Both(T) = Read(T) || interface<R:Numeric> T {
            #[other::private("hidden"),my::flag("visible")]#
            func get($self) -> R;
        };"#;
        let bytes = reflect(
            &parse(source),
            source,
            "demo",
            "Both",
            "my",
            "Generic",
            &UsingTable::default(),
        )
        .unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("Read ( T ) || interface"), "{text}");
        assert!(text.contains("visible"));
        assert!(!text.contains("hidden"));
        assert!(text.contains("demo::get"));
    }

    #[test]
    fn enum_wire_preserves_order_raw_arguments_and_aliases() {
        let source = r#"using Id = i32; export enum Token(Id) {
            #[other::hidden("secret"),logos::regex("[0-9]+", 10)]# Number(1 + 2),
            End(4)
        };"#;
        let items = parse(source);
        let aliases = UsingTable::from([("demo::Id".to_owned(), "i32".to_owned())]);
        let bytes = reflect(&items, source, "demo", "Token", "logos", "Enum", &aliases).unwrap();
        fn text(s: &str) -> Vec<u8> {
            [&(s.len() as u64).to_le_bytes()[..], s.as_bytes()].concat()
        }
        fn count(n: u64) -> Vec<u8> {
            n.to_le_bytes().to_vec()
        }
        assert_eq!(
            bytes,
            [
                text("Token"),
                text("demo::Token"),
                vec![1],
                text("i32"),
                count(2),
                text("Number"),
                text("1 + 2"),
                count(1),
                text("logos::regex"),
                text(r#""[0-9]+", 10"#),
                text("End"),
                text("4"),
                count(0),
                count(0)
            ]
            .concat()
        );
        assert!(reflect(&items, source, "demo", "Token", "logos", "Unit", &aliases).is_err());
        assert!(reflect(&items, source, "demo", "Missing", "logos", "Enum", &aliases).is_err());
    }

    #[test]
    fn function_body_is_complete_without_neighbor_declarations() {
        let source = r#"func f()->i32 { if (true) { return 2; } return 3; } func hidden() {}"#;
        let items = parse(source);
        let bytes = reflect(
            &items,
            source,
            "demo",
            "f",
            "logos",
            "Function",
            &UsingTable::new(),
        )
        .unwrap();
        assert!(bytes.ends_with(b"{ if ( true ) { return 2 ; } return 3 ; }"));
    }

    #[test]
    fn macro_is_not_a_reflection_input() {
        let source = "macro func trace!() {}";
        let items = parse(source);
        assert!(
            reflect(
                &items,
                source,
                "demo",
                "trace",
                "logos",
                "Function",
                &UsingTable::new()
            )
            .unwrap_err()
            .contains("Cannot reflect macro")
        );
    }
}

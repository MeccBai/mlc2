use super::*;
mod binary;
mod modes;

fn parse(source: &str) -> TempModule {
    let tokens = mlc_syntax::lexer::tokenize(source).unwrap();
    let (module, errors) = mlc_syntax::parser::parse(&tokens.tokens, source.len());
    assert!(errors.is_empty(), "{errors:?}");
    module.unwrap()
}

#[test]
fn syntax_paths_distinguish_external_types_from_text_and_shadowed_aliases() {
    let surface = |src| {
        Symbols::from_module(&parse(src))
            .public_surface()
            .unwrap()
            .1
    };
    assert!(surface("export func f(x:Wrap<dep::Point>) {}"));
    assert!(!surface(
        "export func f(x:i32) { val label = \"dep::Point\"; }"
    ));

    let hash = |source: &str, target: &str| {
        let table = [("m::T".to_owned(), target.to_owned())]
            .into_iter()
            .collect();
        template_hash(&parse(source), &table).unwrap()
    };
    let shadowed = "export func<T> id(x:T)->T { val y:T = x; return y; }";
    assert_eq!(hash(shadowed, "i32"), hash(shadowed, "i64"));
    let used = "export func<U> f(x:U) { if (true) { val y:T = 1; } }";
    assert_ne!(hash(used, "i32"), hash(used, "i64"));
}

#[test]
fn alias_hash_tracks_terminal_public_dependencies_only() {
    let table = |module: &TempModule| {
        mlc_semantic::ast::symbols::UsingExpander::module(
            "m",
            module.iter().map(|(item, _)| item),
            |_| None,
        )
        .unwrap()
    };
    let hash = |source: &str| {
        let module = parse(source);
        let mut symbols = Symbols::from_module(&module);
        symbols.summary.using_table = table(&module);
        symbols.public_hash().unwrap()
    };
    let a = hash("using Private = i32; using Mid = i32; export using Public = Mid;");
    assert_eq!(a, hash("using Private = i64; export using Public = i32;"));
    assert_ne!(a, hash("export using Public = i64;"));
    assert_ne!(a, hash("using Public = i32;"));
    assert_ne!(
        hash("func helper(x:i32) {} export using Call = helper;"),
        hash("func helper(x:i64) {} export using Call = helper;")
    );
    assert_ne!(
        hash("using T = i32; export unit Item { pub n:T; };"),
        hash("using T = i64; export unit Item { pub n:T; };")
    );
    assert_eq!(
        hash("using T = i32; unit Hidden { pub n:T; };"),
        hash("using T = i64; unit Hidden { pub n:T; };")
    );
    let template = |ty| {
        let module = parse(&format!(
            "using Spare = {ty}; export func<T> id(x:T)->T{{return x;}}"
        ));
        template_hash(&module, &table(&module)).unwrap()
    };
    assert_eq!(template("i32"), template("i64"));
    assert_eq!(
        hash("using T = i32; export func<T> id(x:T)->T{return x;}"),
        hash("using T = i64; export func<T> id(x:T)->T{return x;}")
    );
    assert_ne!(
        hash("using Width=i32; export generic Arg(T)=interface T {func read($self)->Width;};"),
        hash("using Width=i64; export generic Arg(T)=interface T {func read($self)->Width;};")
    );
    assert_eq!(
        hash("using R=i32; export generic Arg(T)=interface<R:Numeric> T {func read($self)->R;};"),
        hash("using R=i64; export generic Arg(T)=interface<R:Numeric> T {func read($self)->R;};")
    );
    assert_ne!(
        hash("export generic Arg(T)=Read(T) || Write(T);"),
        hash("export generic Arg(T)=Read(T) && Write(T);")
    );
    assert_eq!(
        hash("export generic Arg(T) = Read(T) && Write(T);"),
        hash("export generic Arg(T) { return Read(T)&&Write(T); }")
    );
}

#[test]
fn serialized_private_aliases_are_not_part_of_the_public_digest() {
    let mut symbols = Symbols::from_module(&parse(
        "using Hidden = i32; export using Alias = dep::Name;",
    ));
    symbols
        .summary
        .using_table
        .insert("m::Hidden".into(), "i32".into());
    symbols
        .summary
        .using_table
        .insert("m::Alias".into(), "origin::Item".into());
    let mut loaded: Symbols = from_binary(&to_binary(&symbols).unwrap()).unwrap();
    assert_eq!(loaded, symbols);
    let before = loaded.public_hash().unwrap();
    loaded
        .summary
        .using_table
        .insert("m::Hidden".into(), "i64".into());
    assert_eq!(loaded.public_hash().unwrap(), before);
    loaded
        .summary
        .using_table
        .insert("m::Alias".into(), "other::Item".into());
    assert_ne!(loaded.public_hash().unwrap(), before);
}

#[test]
fn lifetime_contract_is_public_even_without_a_body() {
    let signature = |src| Symbols::from_module(&parse(src));
    let default = signature("export func f(x:$i32,y:$i32)->$i32{return x;}");
    let marked = signature("export func f(x:'$i32,y:$i32)->'$i32{return x;}");
    let changed = signature("export func f(x:$i32,y:'$i32)->'$i32{return y;}");
    let key = marked.public_hash().unwrap();
    assert_ne!(default.public_hash().unwrap(), key);
    assert_ne!(changed.public_hash().unwrap(), key);
    let restored: Symbols = from_binary(&to_binary(&marked).unwrap()).unwrap();
    assert_eq!(restored.public_hash().unwrap(), key);
}

#[test]
fn positions_bodies_and_private_functions_do_not_change_public_signatures() {
    let a = Symbols::from_module(&parse("export func f(x:i32) -> i32 { return x; }"));
    let b = Symbols::from_module(&parse(
        "\n\nfunc private() {}\nexport func f(x:i32) -> i32 { return x+1; }",
    ));
    assert_eq!(a.public_hash().unwrap(), b.public_hash().unwrap());
    let changed = Symbols::from_module(&parse("export func f(x:i64) -> i32 { return 1; }"));
    assert_ne!(a.public_hash().unwrap(), changed.public_hash().unwrap());
}

#[test]
fn generic_hash_ignores_positions_and_ordinary_bodies_but_tracks_private_signatures() {
    let hash = |source| {
        Manifest::source_interface(
            &parse(source),
            &Default::default(),
            Default::default(),
            None,
        )
        .unwrap()
        .config
        .generic_hash
    };
    let a = hash("func<T> f(x:T) -> T { return x; } func helper(x:i32) {}");
    assert!(!a.is_empty());
    assert_eq!(
        a,
        hash("\nfunc<T> f(x:T) -> T { return x; } func helper(x:i32) { val a=x; }")
    );
    assert_ne!(
        a,
        hash("func<T> f(x:T) -> T { return x; } func helper(x:i64) {}")
    );
    assert!(hash("export const func answer()->i32{return 42;}").is_empty());
}

#[test]
fn compact_templates_restore_only_generic_and_macro_implementations() {
    use mlc_syntax::parser::out::TempGlobalStmt::*;
    let module = parse(
        "export unit Box<T>{pub x:T;}; impl Box<T> { api func get($self)->T{return self->x;} }
        export const func answer()->i32{return 42;} func helper(){}
        export const func<T> id(x:T)->T{return x;}
        export macro func<T> echo!(x:T)->T{return x;}",
    );
    let (manifest, bundle) = Manifest::source_artifacts(
        &module,
        &Default::default(),
        Default::default(),
        None,
        "m.mml".into(),
        "m".into(),
    )
    .unwrap();
    let bundle = bundle.unwrap();
    assert_eq!(bundle.source_file, manifest.config.source_file);
    assert_eq!(bundle.module_name, manifest.config.module_name);
    let interface =
        Manifest::source_interface(&module, &Default::default(), Default::default(), None).unwrap();
    assert_eq!(interface.config.generic_hash, manifest.config.generic_hash);
    assert_eq!(interface.config.symbols_hash, manifest.config.symbols_hash);
    let bundle: GenericBundle = from_binary(&to_binary(&bundle).unwrap()).unwrap();
    let mut symbols = manifest.symbols;
    let hash = symbols.public_hash().unwrap();
    symbols
        .summary
        .ctfe_eligibility
        .insert("helper".into(), true);
    assert_eq!(hash, symbols.public_hash().unwrap());
    let restored = bundle.restore(&symbols).unwrap();
    assert_eq!(
        template_hash(&restored, &Default::default()).unwrap(),
        manifest.config.generic_hash
    );
    assert_eq!(restored.len(), module.len());
    for (item, _) in restored {
        match item {
            Func(f) => assert_eq!(f.body.is_some(), f.symbol.name == "id"),
            Interface(i) => assert!(i.body.is_some()),
            MacroFunc(m) => assert!(!m.body.statements.is_empty()),
            Unit(_) => {}
            _ => panic!(),
        }
    }
}

#[test]
fn declaration_order_does_not_change_signature_hash() {
    let a = Symbols::from_module(&parse(
        "export func a() {} export func b() {} unit P { a:i32; }; unit Q { b:i64; };",
    ));
    let b = Symbols::from_module(&parse(
        "unit Q { b:i64; }; export func b() {} unit P { a:i32; }; export func a() {}",
    ));
    assert_eq!(a.public_hash().unwrap(), b.public_hash().unwrap());
}

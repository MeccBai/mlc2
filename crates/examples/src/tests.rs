use super::*;

#[test]
fn listing_contains_each_unique_example() {
    let listing = render("list").unwrap();
    let mut names = std::collections::HashSet::new();
    for example in EXAMPLES {
        assert!(names.insert(example.name));
        assert!(listing.lines().any(|line| line.starts_with(example.name)));
        assert_eq!(render(example.name).unwrap(), example.source);
    }
}

#[test]
fn guide_lists_the_full_catalog_in_cli_order() {
    let guide = include_str!("../../../docs/language/examples.md");
    let listed: Vec<_> = guide
        .lines()
        .filter_map(|line| {
            line.strip_prefix("| ")?
                .split_once(" | [")?
                .1
                .split_once("](")
        })
        .map(|(name, _)| name)
        .collect();
    assert_eq!(
        listed,
        catalog().map(|(name, _, _)| name).collect::<Vec<_>>()
    );
}

#[test]
fn example_headers_match_cli_names_and_source_files() {
    let mut files = std::collections::HashSet::new();
    for example in EXAMPLES {
        let mut lines = example.source.lines();
        let header = lines.next().unwrap();
        assert!(
            header.starts_with(&format!("// {}:", example.name)),
            "{header}"
        );
        let file = format!(
            "{}{}",
            example.name.replace('-', "_"),
            mlc_manifest::SOURCE_SUFFIX
        );
        let run = format!("// Run: mlc run {file}");
        assert_eq!(lines.next(), Some(run.as_str()), "{}", example.name);
        assert!(files.insert(file));
    }
    let sources = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("sources");
    for entry in std::fs::read_dir(sources).unwrap() {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if name.ends_with(mlc_manifest::SOURCE_SUFFIX) {
            assert!(files.remove(&name), "unlisted source: {name}");
        }
    }
    assert!(files.is_empty(), "missing sources: {files:?}");
}

#[test]
fn unknown_example_reports_how_to_list() {
    assert!(render("missing").unwrap_err().contains("mlc example list"));
}

#[test]
fn all_sources_parse() {
    for example in EXAMPLES {
        let tokens = mlc_syntax::lexer::tokenize(example.source).unwrap();
        let (module, errors) = mlc_syntax::parser::parse(&tokens.tokens, example.source.len());
        assert!(errors.is_empty(), "{}: {errors:?}", example.name);
        assert!(module.is_some());
    }
}

use chumsky::{input::ValueInput, prelude::*};

use crate::language::ImportModule;
use crate::language::ValueType;
use crate::lexer::{TokenPack, token::Token};

use super::{
    ParseError, ParseExtra, Spanned,
    func::{function_parser, interface_parser},
    generic::generic_parser,
    out::{
        Span, TempConstraints, TempEnum, TempFunc, TempGeneric, TempGenericParam, TempGlobalStmt,
        TempInterface, TempModule, TempPath, TempType, TempUnit, TempUnitMember, TempUsing,
        TempVar, TempVisibility,
    },
    split::{attributes, keyword, operator, path, spanned_ident, type_parser, visibility},
};

mod resource;
enum RawItem {
    Driver(TempFunc),
    DriverAttribute(String),
    Inject(super::out::TempInject),
    Import(TempPath),
    Function(TempFunc),
    Macro(super::out::TempMacroFunc),
    MacroBinding(super::out::TempMacroBinding),
    MacroUnit(super::out::TempMacroUnit),
    Interface(TempInterface),
    Unit {
        primary: bool,
        resource: Option<super::out::TempResource>,
        name: Spanned<String>,
        generics: Vec<TempGenericParam>,
        aliases: Vec<TempUnitMember>,
        members: Vec<TempUnitMember>,
        macro_units: Vec<Spanned<TempPath>>,
        is_union: bool,
        propagate: bool,
    },
    Using(Vec<(Spanned<String>, Spanned<TempType>)>),
    Generic {
        name: Spanned<String>,
        parameters: Vec<TempGenericParam>,
        requirements: Vec<Spanned<TempConstraints>>,
    },
    Enum {
        propagate: bool,
        name: Spanned<String>,
        variants: Vec<(
            Vec<String>,
            (Spanned<String>, Option<Spanned<super::out::TempExpr>>),
        )>,
        underlying: Option<Spanned<TempType>>,
    },
}

type ConditionalItem = (Vec<String>, Spanned<TempGlobalStmt>);

// Only grouped aliases need a list. Ordinary declarations go straight into the module.
enum ParsedItem {
    Single(ConditionalItem),
    Aliases(Vec<ConditionalItem>),
}

fn item_parser<'tokens, I>() -> impl Parser<'tokens, I, ParsedItem, ParseExtra<'tokens>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let import = keyword(Token::Import)
        .ignore_then(path())
        .then_ignore(keyword(Token::Semicolon))
        .map(RawItem::Import);

    let member = super::split::custom_attributes()
        .then(
            keyword(Token::Public)
                .or_not()
                .map(|public| public.is_some())
                .then(spanned_ident())
                .then_ignore(operator(Token::Colon))
                .then(type_parser())
                .then_ignore(keyword(Token::Semicolon)),
        )
        .map(
            |(attributes, ((public, (name, name_span)), ty))| TempUnitMember {
                attributes,
                name,
                name_span,
                ty,
                public,
            },
        );
    let alias = keyword(Token::Public)
        .or_not()
        .then(keyword(Token::Using).ignore_then(spanned_ident()))
        .then_ignore(operator(Token::Assign))
        .then(type_parser())
        .then_ignore(keyword(Token::Semicolon))
        .map(|((public, (name, name_span)), ty)| TempUnitMember {
            public: public.is_some(),
            name,
            name_span,
            ty,
            attributes: vec![],
        });
    let aggregate_name = super::split::declaration_params()
        .then(spanned_ident())
        .then(super::split::declaration_params())
        .try_map(|((prefix, name), suffix), span| {
            if !prefix.is_empty() && !suffix.is_empty() {
                return Err(Rich::custom(
                    span,
                    "Declare generic parameters either before or after the name, not both",
                ));
            }
            Ok((name, if prefix.is_empty() { suffix } else { prefix }))
        });
    let unit = keyword(Token::Unit)
        .ignore_then(aggregate_name.clone())
        .then(
            operator(Token::Colon)
                .ignore_then(
                    path()
                        .map_with(|path, extra| (path, extra.span()))
                        .separated_by(operator(Token::LogicalAnd))
                        .at_least(1)
                        .collect::<Vec<_>>(),
                )
                .or_not()
                .map(Option::unwrap_or_default),
        )
        .then(
            alias
                .map(|a| (true, a))
                .or(member.map(|m| (false, m)))
                .repeated()
                .collect::<Vec<_>>()
                .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace))
                .then_ignore(keyword(Token::Semicolon).or_not())
                .map(Some)
                .or(keyword(Token::Semicolon).to(None)),
        )
        .map(|(((name, generics), macro_units), members)| {
            let primary = members.is_none();
            let mut aliases = vec![];
            let mut fields = vec![];
            for (alias, item) in members.unwrap_or_default() {
                if alias {
                    aliases.push(item)
                } else {
                    fields.push(item)
                }
            }
            RawItem::Unit {
                primary,
                aliases,
                resource: None,
                name,
                generics,
                members: fields,
                macro_units,
                is_union: false,
                propagate: false,
            }
        });

    let union = keyword(Token::Union)
        .ignore_then(aggregate_name)
        .then(
            type_parser()
                .separated_by(operator(Token::Comma))
                .at_least(1)
                .allow_trailing()
                .collect::<Vec<_>>()
                .delimited_by(keyword(Token::LeftBracket), keyword(Token::RightBracket))
                .map(|v| (v, false))
                .or(operator(Token::Assign)
                    .ignore_then(type_parser())
                    .then_ignore(operator(Token::Question))
                    .then(type_parser())
                    .map(|(a, b)| (vec![a, b], true))),
        )
        .then_ignore(keyword(Token::Semicolon))
        .map(
            |((name, generics), (candidates, propagate))| RawItem::Unit {
                resource: None,
                macro_units: vec![],
                name,
                generics,
                primary: false,
                is_union: true,
                propagate,
                aliases: vec![],
                members: candidates
                    .into_iter()
                    .enumerate()
                    .map(|(index, ty)| TempUnitMember {
                        attributes: Vec::new(),
                        name: format!("$variant{index}"),
                        name_span: ty.1,
                        ty,
                        public: false,
                    })
                    .collect(),
            },
        );

    // Keep the final identifier's span for diagnostics and editor navigation.
    let inferred_alias = super::split::ident()
        .then_ignore(operator(Token::ColonColon))
        .repeated()
        .collect::<Vec<_>>()
        .then(spanned_ident())
        .map_with(|(mut segments, name), extra| {
            segments.push(name.0.clone());
            (name, (TempType::Path(TempPath { segments }), extra.span()))
        })
        .boxed();
    let inferred = keyword(Token::Default)
        .then_ignore(operator(Token::Assign))
        .ignore_then(
            inferred_alias
                .clone()
                .separated_by(operator(Token::Comma))
                .at_least(1)
                .allow_trailing()
                .collect::<Vec<_>>()
                .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace))
                .or(inferred_alias.map(|alias| vec![alias])),
        );
    let named = spanned_ident()
        .then_ignore(operator(Token::Assign))
        .then(type_parser())
        .map(|alias| vec![alias]);
    let using = keyword(Token::Using)
        .ignore_then(inferred.or(named))
        .then_ignore(keyword(Token::Semicolon))
        .map(RawItem::Using)
        .boxed();

    let generic = generic_parser().map(|((name, parameters), requirements)| RawItem::Generic {
        name,
        parameters,
        requirements,
    });

    let function = function_parser().map(RawItem::Function);
    let interface = interface_parser().map(RawItem::Interface);

    let variant = super::split::custom_attributes()
        .then(
            spanned_ident().then(
                super::expr::expression_parser()
                    .delimited_by(keyword(Token::LParen), keyword(Token::RParen))
                    .or_not(),
            ),
        )
        .boxed();
    let enum_ = keyword(Token::Enum)
        .ignore_then(spanned_ident())
        .then(
            type_parser()
                .delimited_by(keyword(Token::LParen), keyword(Token::RParen))
                .or_not(),
        )
        .then(
            variant
                .clone()
                .separated_by(operator(Token::Comma))
                .at_least(1)
                .allow_trailing()
                .collect::<Vec<_>>()
                .delimited_by(keyword(Token::LBrace), keyword(Token::RBrace))
                .then_ignore(keyword(Token::Semicolon).or_not())
                .map(|v| (v, false))
                .or(operator(Token::Assign)
                    .ignore_then(variant.clone())
                    .then_ignore(operator(Token::Question))
                    .then(variant)
                    .then_ignore(keyword(Token::Semicolon))
                    .map(|(a, b)| (vec![a, b], true))),
        )
        .try_map(|((name, underlying), (variants, propagate)), span| {
            if underlying.is_some() && variants.iter().any(|(_, (_, value))| value.is_none()) {
                return Err(Rich::custom(
                    span,
                    "Typed enum variants require a constant value in parentheses",
                ));
            }
            Ok(RawItem::Enum {
                propagate,
                name,
                underlying,
                variants,
            })
        });

    let global_variable = keyword(Token::Global)
        .ignore_then(choice((
            keyword(Token::Variable).to(ValueType::Flex),
            keyword(Token::Value).to(ValueType::Final),
            keyword(Token::Constant).to(ValueType::Constant),
        )))
        .then(spanned_ident())
        .then(operator(Token::Colon).ignore_then(type_parser()).or_not())
        .then(operator(Token::Assign).ignore_then(super::expr::expression_parser()))
        .then_ignore(keyword(Token::Semicolon))
        .map(|(((value_type, (name, name_span)), ty), initializer)| {
            TempGlobalStmt::Variable(TempVar {
                attributes: Vec::new(),
                exported: false,
                name,
                name_span,
                ty,
                initializer,
                value_type,
            })
        });

    let global_variable = attributes()
        .then(keyword(Token::Export).or_not())
        .then(global_variable)
        .try_map(|((attrs, export), mut item), span| {
            if let TempGlobalStmt::Variable(var) = &mut item {
                var.attributes = attrs.iter().filter(|a| a.contains("::")).cloned().collect();
                var.exported = export.is_some();
                if var.exported && var.value_type == ValueType::Flex {
                    return Err(Rich::custom(
                        span,
                        "Only global val and global const can be exported",
                    ));
                }
            }
            let attrs: Vec<_> = attrs.into_iter().filter(|a| !a.contains("::")).collect();
            if attrs.iter().any(|a| !target_attribute(a)) {
                return Err(Rich::custom(
                    span,
                    "Only target attributes apply to globals",
                ));
            }
            Ok(ParsedItem::Single((attrs, (item, span))))
        });

    use super::out::{TempInject, TempInjectArg};
    let code_of = super::macros::ident("std")
        .then_ignore(operator(Token::ColonColon))
        .then_ignore(super::macros::ident("meta"))
        .then_ignore(operator(Token::ColonColon))
        .then_ignore(super::macros::ident("code_of"))
        .ignore_then(path().delimited_by(keyword(Token::LParen), keyword(Token::RParen)))
        .map(TempInjectArg::CodeOf);
    let argument = code_of
        .or(super::expr::expression_parser().map(|(expr, _)| TempInjectArg::Value(expr)))
        .map_with(|arg, e| (arg, e.span()));
    let inject = super::macros::ident("inject")
        .ignore_then(super::split::ident())
        .then_ignore(operator(Token::ColonColon))
        .then(super::split::ident())
        .then_ignore(keyword(Token::Hash))
        .then(
            argument
                .separated_by(operator(Token::Comma))
                .allow_trailing()
                .collect()
                .delimited_by(keyword(Token::LParen), keyword(Token::RParen)),
        )
        .then_ignore(keyword(Token::Semicolon))
        .map(|((target, entry), args)| {
            RawItem::Inject(TempInject {
                target,
                entry,
                args,
            })
        })
        .boxed();
    let driver = super::macros::ident("driver")
        .ignore_then(function_parser())
        .map(RawItem::Driver)
        .boxed();
    let attribute = super::macros::ident("attribute")
        .ignore_then(super::split::ident())
        .then_ignore(keyword(Token::Semicolon))
        .map(RawItem::DriverAttribute);

    let declaration = attributes()
        .then(visibility().map_with(|visibility, extra| (visibility, extra.span())))
        .then(choice((
            super::macros::declaration().map(RawItem::Macro),
            super::macros::unit().map(RawItem::MacroUnit),
            super::macros::binding(true).map(RawItem::MacroBinding),
            inject,
            driver,
            attribute,
            import,
            resource::parser(),
            union,
            unit,
            using,
            generic,
            enum_,
            interface,
            function,
        )))
        .try_map(|((attributes, (visibility, visibility_span)), raw), span| {
            let (conditions, attributes): (Vec<_>, Vec<_>) =
                attributes.into_iter().partition(|a| target_attribute(a));
            if matches!(raw, RawItem::MacroUnit(_)) && attributes.iter().any(|a| !a.contains("::"))
            {
                return Err(Rich::custom(
                    visibility_span,
                    "Set attributes on individual macro bindings",
                ));
            }
            if !matches!(raw, RawItem::Interface(_) | RawItem::MacroBinding(_))
                && matches!(visibility, TempVisibility::Public | TempVisibility::Api)
            {
                return Err(Rich::custom(
                    visibility_span,
                    "pub and api are only valid for interfaces",
                ));
            }
            let item = match raw {
                RawItem::Driver(mut f) => {
                    if visibility != TempVisibility::Export
                        || f.symbol.constant
                        || !f.symbol.generics.is_empty()
                        || f.body.is_none()
                    {
                        return Err(Rich::custom(
                            span,
                            "Driver entry must be an exported non-generic driver func with a body",
                        ));
                    }
                    f.symbol.visibility = visibility;
                    f.symbol.attributes = attributes;
                    TempGlobalStmt::Driver(f)
                }
                RawItem::DriverAttribute(name) => {
                    if visibility != TempVisibility::Export || !attributes.is_empty() {
                        return Err(Rich::custom(span, "Expected export attribute name;"));
                    }
                    TempGlobalStmt::DriverAttribute(name)
                }
                RawItem::Inject(call) => {
                    if visibility != TempVisibility::Private || !attributes.is_empty() {
                        return Err(Rich::custom(
                            span,
                            "inject does not accept visibility or attributes",
                        ));
                    }
                    TempGlobalStmt::Inject(call)
                }
                RawItem::Import(path) => TempGlobalStmt::Import(ImportModule::new(
                    path.segments,
                    matches!(visibility, TempVisibility::Export),
                )),
                RawItem::Macro(mut function) => {
                    function.attributes = attributes;
                    function.visibility = visibility;
                    TempGlobalStmt::MacroFunc(function)
                }
                RawItem::MacroBinding(mut binding) => {
                    binding.symbol.visibility = visibility;
                    binding.symbol.attributes = attributes;
                    TempGlobalStmt::MacroBinding(binding)
                }
                RawItem::MacroUnit(mut unit) => {
                    unit.attributes = attributes;
                    unit.visibility = visibility;
                    TempGlobalStmt::MacroUnit(unit)
                }
                RawItem::Function(mut function) => {
                    function.symbol.visibility = visibility;
                    function.symbol.attributes = attributes;
                    TempGlobalStmt::Func(function)
                }
                RawItem::Interface(mut interface) => {
                    interface.symbol.visibility = visibility;
                    interface.symbol.attributes = attributes;
                    TempGlobalStmt::Interface(interface)
                }
                RawItem::Unit {
                    primary,
                    resource,
                    name: (name, name_span),
                    generics,
                    aliases,
                    members,
                    macro_units,
                    is_union,
                    propagate,
                } => TempGlobalStmt::Unit(TempUnit {
                    primary,
                    resource,
                    macro_units,
                    is_union,
                    propagate,
                    visibility,
                    name,
                    name_span,
                    generics,
                    aliases,
                    members,
                    attributes,
                }),
                RawItem::Using(aliases) => {
                    return Ok(ParsedItem::Aliases(
                        aliases
                            .into_iter()
                            .map(|((name, name_span), target)| {
                                let item = TempGlobalStmt::Using(TempUsing {
                                    attributes: attributes.clone(),
                                    macro_target: false,
                                    visibility,
                                    name,
                                    name_span,
                                    target,
                                });
                                (conditions.clone(), (item, span))
                            })
                            .collect(),
                    ));
                }
                RawItem::Generic {
                    name: (name, name_span),
                    parameters,
                    requirements,
                } => TempGlobalStmt::Generic(TempGeneric {
                    visibility,
                    name,
                    name_span,
                    requirements,
                    parameters,
                    attributes,
                }),
                RawItem::Enum {
                    propagate,
                    name: (name, name_span),
                    variants,
                    underlying,
                } => TempGlobalStmt::Enum(TempEnum {
                    propagate,
                    visibility,
                    name,
                    name_span,
                    variant_attributes: variants.iter().map(|(attrs, _)| attrs.clone()).collect(),
                    values: variants
                        .iter()
                        .map(|(_, (_, value))| value.clone())
                        .collect(),
                    variants: variants.into_iter().map(|(_, (name, _))| name).collect(),
                    underlying,
                    attributes,
                }),
            };
            Ok(ParsedItem::Single((conditions, (item, span))))
        })
        .labelled("module declaration");

    choice((global_variable, declaration))
        .labelled("module item")
        .boxed()
}

pub(super) fn target_attribute(name: &str) -> bool {
    matches!(name.split('(').next(), Some("os" | "arch" | "abi"))
}

pub fn module_parser<'tokens, I>()
-> impl Parser<'tokens, I, TempModule, extra::Err<ParseError<'tokens>>> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    documented_module_parser().map(|items| items.into_iter().map(|(_, (_, item))| item).collect())
}

pub(super) fn documented_module_parser<'tokens, I>() -> impl Parser<
    'tokens,
    I,
    Vec<(Option<super::documentation::DocBlock>, ConditionalItem)>,
    extra::Err<ParseError<'tokens>>,
> + Clone
where
    I: ValueInput<'tokens, Token = TokenPack, Span = Span>,
{
    let declarations = super::documentation::parser()
        .or_not()
        .then(item_parser())
        .repeated();
    empty()
        .to(Vec::new())
        .foldl_with(declarations, |mut module, (doc, item), extra| {
            // Lift into the same conditional declaration group. A disabled
            // parent must not leak private functions into the module.
            if !extra.state().is_empty() {
                let conditions = match &item {
                    ParsedItem::Single((conditions, _)) => conditions.clone(),
                    ParsedItem::Aliases(_) => Vec::new(),
                };
                module.extend(extra.state().drain(..).map(|(f, span)| {
                    (None, (conditions.clone(), (TempGlobalStmt::Func(f), span)))
                }));
            }
            match item {
                ParsedItem::Single(item) => module.push((doc, item)),
                ParsedItem::Aliases(aliases) => {
                    module.extend(aliases.into_iter().map(|item| (doc.clone(), item)))
                }
            }
            module
        })
        .then_ignore(end())
        .with_state(super::Lifted::from(Vec::new()))
        .boxed()
}

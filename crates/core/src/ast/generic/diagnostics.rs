//! Preserve the first failed requirement instead of reducing it to a boolean.
use super::*;

impl GenericIndex {
    pub(crate) fn matches_with_reference(
        self,
        ty: TypeIndex,
        symbols: &mut dyn Resolution,
        allow_reference: bool,
    ) -> bool {
        self.first_failure(ty, symbols).is_none()
            || (allow_reference
                && ty.is_ref(symbols)
                && ty
                    .deref(symbols)
                    .is_some_and(|base| self.first_failure(base, symbols).is_none()))
    }
    pub(crate) fn check_and_submit(
        self,
        param: TypeIndex,
        symbols: &mut dyn Resolution,
        config: &mut Config,
        span: Span,
    ) -> bool {
        self.resolve_implementations(param, symbols, config, span)
            .is_some()
    }
    pub(crate) fn resolve_implementations(
        self,
        param: TypeIndex,
        symbols: &mut dyn Resolution,
        config: &mut Config,
        span: Span,
    ) -> Option<HashMap<String, crate::ast::arena::InterfaceIndex>> {
        let mut bindings = HashMap::new();
        for rule in &symbols.get_generic(self).requires {
            if let Constraints::Using(name, id) = rule {
                let Some(ty) =
                    crate::ast::types::callable::associated_type(param, name, symbols, None)
                else {
                    crate::ast::const_generic::invalid(
                        config,
                        &format!(
                            "Type `{}` requires public associated type `{name}`",
                            param.format(symbols)
                        ),
                        span,
                    );
                    return None;
                };
                bindings.insert(*id, ty);
            }
        }
        if !bindings.is_empty() {
            let mut requirement = symbols.get_generic(self).clone();
            requirement
                .requires
                .retain(|rule| !matches!(rule, Constraints::Using(..)));
            requirement.substitute_interfaces(
                config,
                &bindings,
                symbols,
                &Default::default(),
                span,
            )?;
            let key = format!("$associated:{self:?}:{param:?}");
            let instance = symbols
                .local_mut()
                .generics
                .requires
                .insert_instance(key, requirement);
            return instance.resolve_implementations(param, symbols, config, span);
        }
        let mut implementations = HashMap::new();
        for rule in symbols.get_generic(self).requires.clone() {
            if let Constraints::Interface(method) = rule
                && let Some(index) = method.implementation(config, param, symbols, span)
            {
                implementations.insert(method.name, index);
            }
            if config.is_poisoned() {
                return None;
            }
        }
        self.check_resolved(param, symbols, config, span, |name| {
            implementations.get(name).copied()
        })
        .then_some(implementations)
    }
    pub(crate) fn check_resolved(
        self,
        param: TypeIndex,
        symbols: &dyn Resolution,
        config: &mut Config,
        span: Span,
        resolved: impl Fn(&str) -> Option<crate::ast::arena::InterfaceIndex>,
    ) -> bool {
        if let Some((requirement, reason)) = self.resolved_failure(param, symbols, resolved) {
            config.submit_error(
                CompileError::IllegalUse(IllegalUseError::RequirementUnmet {
                    ty: param.format(symbols),
                    requirement,
                    reason,
                }),
                span,
            );
            return false;
        }
        true
    }

    pub(crate) fn first_failure(
        self,
        param: TypeIndex,
        symbols: &dyn Resolution,
    ) -> Option<(String, String)> {
        self.resolved_failure(param, symbols, |_| None)
    }
    fn resolved_failure(
        self,
        param: TypeIndex,
        symbols: &dyn Resolution,
        resolved: impl Fn(&str) -> Option<crate::ast::arena::InterfaceIndex>,
    ) -> Option<(String, String)> {
        let generic = symbols.get_generic(self);
        for constraint in &generic.requires {
            let (rule, reason) = match constraint {
                Constraints::Using(name, _) if !constraint.check(param, symbols) => (
                    format!("using {name}"),
                    "a public associated type is required".into(),
                ),
                Constraints::Type(rule) if !rule.check(param, symbols) => {
                    let (name, reason) = match rule {
                        GenericTypeRequire::Operator(op) => (
                            format!(
                                "generic_operator<{}>",
                                crate::ast::attribute::operator_name(op)
                            ),
                            "the type must support this operator unambiguously".into(),
                        ),
                        GenericTypeRequire::Integer => (
                            "generic_is_int".into(),
                            "an integer type is required".into(),
                        ),
                        GenericTypeRequire::Float => (
                            "generic_is_float".into(),
                            "a floating-point type is required".into(),
                        ),
                        GenericTypeRequire::Signed => (
                            "generic_is_signed".into(),
                            "a signed numeric type is required".into(),
                        ),
                        GenericTypeRequire::MinBits(bits) => (
                            format!("generic_min_bits<{bits}>"),
                            format!(
                                "requires at least {bits} bits, but the type has {} bits",
                                param.size(symbols) * 8
                            ),
                        ),
                        GenericTypeRequire::MaxBits(bits) => (
                            format!("generic_max_bits<{bits}>"),
                            format!(
                                "requires at most {bits} bits, but the type has {} bits",
                                param.size(symbols) * 8
                            ),
                        ),
                    };
                    (name, reason)
                }
                Constraints::Interface(rule) => {
                    let failure = match resolved(&rule.name) {
                        Some(index) => rule.signature_failure(index, &rule.name, symbols),
                        None => rule.failure(param, symbols),
                    };
                    let Some(reason) = failure else {
                        continue;
                    };
                    let receiver = rule.receiver.spelling();
                    let mut params = vec![];
                    if !receiver.is_empty() {
                        params.push(receiver.to_owned());
                    }
                    params.extend(
                        rule.params
                            .iter()
                            .map(|(ty, name)| format!("{name}:{}", ty.format(symbols))),
                    );
                    let ret = rule
                        .ret_type
                        .map(|ty| format!(" -> {}", ty.format(symbols)))
                        .unwrap_or_default();
                    (
                        format!("func {}({}){ret}", rule.name, params.join(", ")),
                        reason,
                    )
                }
                _ => continue,
            };
            return Some((rule, reason));
        }
        None
    }
}

impl InterfaceRequire {
    pub(crate) fn failure(&self, param: TypeIndex, symbols: &dyn Resolution) -> Option<String> {
        let param_name = symbols.get_type(param).unqualified(symbols).format(symbols);
        let name = SymbolName::callable(Some(&param_name), &self.name);
        let Some(index) = symbols.associated_interface(param, &name) else {
            return Some(format!("required interface `{name}` was not found"));
        };
        self.signature_failure(index, &name, symbols)
    }

    pub(crate) fn signature_failure(
        &self,
        index: crate::ast::arena::InterfaceIndex,
        name: &str,
        symbols: &dyn Resolution,
    ) -> Option<String> {
        let interface = symbols.get_interface_regular(index);
        if !interface.public {
            return Some(format!("interface `{name}` is not public"));
        }
        let valid_return = match (self.ret_type, interface.ret_type) {
            (Some(expected), Some(found)) => expected.type_check(false, &found, symbols),
            (None, None) => true,
            _ => false,
        };
        if !valid_return {
            let format = |ty: Option<TypeIndex>| {
                ty.map(|ty| ty.format(symbols))
                    .unwrap_or_else(|| "void".into())
            };
            return Some(format!(
                "return type must be {}, but found {}",
                format(self.ret_type),
                format(interface.ret_type)
            ));
        }
        if self.receiver.mutable() != interface.receiver.mutable() {
            return Some("receiver mutability does not match the requirement".into());
        }
        if self.receiver != interface.receiver {
            return Some("self parameter does not match the requirement".into());
        }
        if self.params.len() != interface.params.len() {
            return Some(format!(
                "expected {} parameters, but found {}",
                self.params.len(),
                interface.params.len()
            ));
        }
        for (position, ((expected, _), (found, _))) in
            self.params.iter().zip(&interface.params).enumerate()
        {
            // Callers provide a value meeting the requirement. The implementation
            // must accept that value, including its callback contract.
            let compatible = if expected.contains_function_pointer(symbols) {
                found.type_check(false, expected, symbols)
            } else {
                expected.type_check(false, found, symbols)
            };
            if !compatible {
                return Some(format!(
                    "parameter {} must have type {}, but found {}",
                    position + 1,
                    expected.format(symbols),
                    found.format(symbols)
                ));
            }
        }
        if !interface.contract.fits(
            &self.contract,
            interface
                .receiver_type
                .into_iter()
                .chain(interface.params.iter().map(|p| p.0))
                .map(Some),
            interface.ret_type,
            symbols,
        ) {
            return Some(format!(
                "interface `{name}` may return references from inputs outside the required lifetime contract"
            ));
        }
        None
    }
}

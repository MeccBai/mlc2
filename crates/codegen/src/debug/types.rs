use super::{DebugInfoBuilder, quoted};
use crate::ast::{
    Function, TypeIndex,
    linear::ConstantData,
    symbols::PackageSymbolTable,
    types::{CompileType, base_type::DataType},
};
use mlc_semantic::ast::ops::*;
use mlc_type::{Lookup, VariantLayout};

impl DebugInfoBuilder {
    pub(super) fn debug_type(
        &mut self,
        ty: TypeIndex,
        package: &PackageSymbolTable,
    ) -> Option<usize> {
        if ty.is_empty() {
            return None;
        }
        if let Some(id) = self.types.get(&ty) {
            return Some(*id);
        }
        let source = package.get_type(ty).unqualified(package);
        if matches!(
            source,
            CompileType::TypePack(_) | CompileType::MacroType(_) | CompileType::Generic(_)
        ) {
            return None;
        }

        // Reserve the node before descending so that references back to a unit
        // under construction can point at the final structure definition.
        let id = self.node(String::new());
        self.types.insert(ty, id);
        let layout = ty.layout(package);
        let size = layout.size * 8;
        let align = layout.align * 8;
        let text = match source {
            CompileType::Base(base) => {
                let encoding = match base.data_type() {
                    DataType::Boolean => "DW_ATE_boolean",
                    DataType::Float => "DW_ATE_float",
                    DataType::Integer if base.signed() => "DW_ATE_signed",
                    DataType::Integer => "DW_ATE_unsigned",
                };
                Self::basic_type(&base.name(), size, encoding)
            }
            CompileType::Ref(reference) => {
                let layout = package.target_layout();
                let mut pointee = self.debug_type(reference.base, package);
                for _ in 1..reference.level {
                    pointee = Some(self.pointer_type(pointee, layout.ptr_size, layout.ptr_align));
                }
                if reference.ownership {
                    let pointer = self.pointer_type(pointee, layout.ptr_size, layout.ptr_align);
                    let count = self.node(Self::basic_type(
                        &format!("u{}", layout.ptr_size * 8),
                        layout.ptr_size * 8,
                        "DW_ATE_unsigned",
                    ));
                    let pair = layout.resource_layout();
                    let data = self.member_type(
                        id,
                        "data",
                        pointer,
                        pair.data.size,
                        pair.data.align,
                        pair.data.offset,
                    );
                    let length = self.member_type(
                        id,
                        "count",
                        count,
                        pair.length.size,
                        pair.length.align,
                        pair.length.offset,
                    );
                    self.structure_type(&reference.format(package), size, align, &[data, length])
                } else {
                    Self::pointer_definition(pointee, layout.ptr_size, layout.ptr_align)
                }
            }
            CompileType::Str => {
                let layout = package.target_layout();
                let byte = self.node(Self::basic_type("u8", 8, "DW_ATE_unsigned"));
                let pointer = self.pointer_type(Some(byte), layout.ptr_size, layout.ptr_align);
                let length_type = self.node(Self::basic_type("u64", 64, "DW_ATE_unsigned"));
                let pair = layout.str_layout();
                let data = self.member_type(
                    id,
                    "data",
                    pointer,
                    pair.data.size,
                    pair.data.align,
                    pair.data.offset,
                );
                let length = self.member_type(
                    id,
                    "length",
                    length_type,
                    pair.length.size,
                    pair.length.align,
                    pair.length.offset,
                );
                self.structure_type("str", size, align, &[data, length])
            }
            CompileType::List(list) => {
                let element = metadata_ref(self.debug_type(list.element_type, package));
                let range = self.node(format!("!DISubrange(count: {})", list.length));
                let elements = self.tuple([Some(range)]);
                format!(
                    "!DICompositeType(tag: DW_TAG_array_type, baseType: {element}, size: {size}, align: {align}, elements: !{elements})"
                )
            }
            CompileType::Unit(unit) => {
                if !self.optimized
                    && let Some(variant) = &unit.variant
                {
                    let members = self.union_members(id, &unit.name, variant, package);
                    let text = self.structure_type(&unit.name, size, align, &members);
                    self.nodes[id] = text;
                    return Some(id);
                }
                let mut members = Vec::new();
                if unit.variant.is_none() {
                    for (member, field) in unit.members.iter().zip(unit.field_layouts(package)) {
                        if let Some(base) = self.debug_type(member.member_type, package) {
                            members.push(self.member_type(
                                id,
                                &member.name,
                                base,
                                field.size,
                                field.align,
                                field.offset,
                            ));
                        }
                    }
                }
                self.structure_type(&unit.name, size, align, &members)
            }
            CompileType::Enum(enumeration) => {
                let base = metadata_ref(self.debug_type(enumeration.underlying, package));
                let name = quoted(&enumeration.name);
                if enumeration.underlying.is_integer(package) {
                    let unsigned = !enumeration.underlying.is_signed(package);
                    let mut enumerators = Vec::new();
                    for (name, value) in enumeration.variants.iter().zip(&enumeration.values) {
                        if let ConstantData::Scalar(value) = value {
                            let ordinal = if unsigned {
                                value.value.parse::<u64>().ok().map(|n| n.to_string())
                            } else {
                                value.value.parse::<i64>().ok().map(|n| n.to_string())
                            };
                            if let Some(ordinal) = ordinal {
                                let name = quoted(name);
                                enumerators.push(Some(self.node(format!(
                                    "!DIEnumerator(name: \"{name}\", value: {ordinal}, isUnsigned: {unsigned})"
                                ))));
                            }
                        }
                    }
                    let elements = self.tuple(enumerators);
                    format!(
                        "!DICompositeType(tag: DW_TAG_enumeration_type, name: \"{name}\", baseType: {base}, size: {size}, align: {align}, elements: !{elements})"
                    )
                } else {
                    // LLVM's DIEnumerator stores integers only.
                    format!(
                        "!DIDerivedType(tag: DW_TAG_typedef, name: \"{name}\", baseType: {base})"
                    )
                }
            }
            CompileType::Function(signature) => {
                let parameters = signature
                    .params
                    .iter()
                    .copied()
                    .chain(signature.variadic.then(TypeIndex::empty));
                let signature = self.signature(signature.returns, parameters, package);
                let layout = package.target_layout();
                Self::pointer_definition(Some(signature), layout.ptr_size, layout.ptr_align)
            }
            CompileType::TypePack(_)
            | CompileType::MacroType(_)
            | CompileType::Generic(_)
            | CompileType::Qualified { .. } => {
                unreachable!("debug type lookup already filters non-runtime types")
            }
        };
        self.nodes[id] = text;
        Some(id)
    }

    pub(super) fn function_signature(
        &mut self,
        function: &Function,
        package: &PackageSymbolTable,
    ) -> usize {
        match function {
            Function::Func(body) => {
                let symbol = package.get_function(body.symbol, false);
                self.signature(
                    symbol.ret_type,
                    symbol.params.iter().map(|(ty, _)| *ty),
                    package,
                )
            }
            Function::Interface(body) => {
                let symbol = package.get_interface(body.symbol, false);
                let params = symbol
                    .receiver_type
                    .into_iter()
                    .chain(symbol.params.iter().map(|(ty, _)| *ty));
                self.signature(symbol.ret_type, params, package)
            }
        }
    }

    fn signature(
        &mut self,
        result: Option<TypeIndex>,
        params: impl IntoIterator<Item = TypeIndex>,
        package: &PackageSymbolTable,
    ) -> usize {
        let result = result.and_then(|ty| self.debug_type(ty, package));
        let mut types = vec![result];
        for param in params {
            types.push(self.debug_type(param, package));
        }
        let types = self.tuple(types);
        self.node(format!("!DISubroutineType(types: !{types})"))
    }

    // CodeView exposes the physical tag and overlapping payload fields to LLDB.
    fn union_members(
        &mut self,
        scope: usize,
        name: &str,
        variant: &crate::ast::types::UnionType,
        package: &PackageSymbolTable,
    ) -> Vec<usize> {
        use std::fmt::Write;
        let layout = variant.layout(package);
        let size = layout.payload.size;
        let align = layout.payload.align;
        let tag_type = self.node(Self::basic_type(
            "u32",
            layout.tag.size * 8,
            "DW_ATE_unsigned",
        ));
        let tag = self.member_type(
            scope,
            "__mlc_tag",
            tag_type,
            layout.tag.size,
            layout.tag.align,
            layout.tag.offset,
        );
        let payload_type = self.node(String::new());
        let mut variants = Vec::new();
        for (index, &candidate) in variant.candidates.iter().enumerate() {
            let Some(base) = self.debug_type(candidate, package) else {
                continue;
            };
            let mut field = format!(
                "__mlc_variant_{}_",
                crate::ast::types::UnionType::tag_for_index(index)
            );
            for byte in candidate.format(package).bytes() {
                write!(field, "{byte:02x}").expect("String write");
            }
            let candidate = candidate.layout(package);
            variants.push(Some(self.member_type(
                payload_type,
                &field,
                base,
                candidate.size,
                candidate.align,
                0,
            )));
        }
        let elements = self.tuple(variants);
        let name = quoted(&format!("{name}::__mlc_payload"));
        self.nodes[payload_type] = format!(
            "distinct !DICompositeType(tag: DW_TAG_union_type, name: \"{name}\", size: {}, align: {}, elements: !{elements})",
            size * 8,
            align * 8
        );
        let payload = self.member_type(
            scope,
            "__mlc_payload",
            payload_type,
            size,
            align,
            layout.payload.offset,
        );
        vec![tag, payload]
    }

    fn tuple(&mut self, nodes: impl IntoIterator<Item = Option<usize>>) -> usize {
        let refs = nodes
            .into_iter()
            .map(metadata_ref)
            .collect::<Vec<_>>()
            .join(", ");
        self.node(format!("!{{{refs}}}"))
    }

    fn basic_type(name: &str, bits: usize, encoding: &str) -> String {
        let name = quoted(name);
        format!("!DIBasicType(name: \"{name}\", size: {bits}, encoding: {encoding})")
    }

    fn pointer_type(&mut self, pointee: Option<usize>, size: usize, align: usize) -> usize {
        self.node(Self::pointer_definition(pointee, size, align))
    }

    fn pointer_definition(pointee: Option<usize>, size: usize, align: usize) -> String {
        let base = metadata_ref(pointee);
        let (size, align) = (size * 8, align * 8);
        format!(
            "!DIDerivedType(tag: DW_TAG_pointer_type, baseType: {base}, size: {size}, align: {align})"
        )
    }

    fn member_type(
        &mut self,
        scope: usize,
        name: &str,
        base: usize,
        size: usize,
        align: usize,
        offset: usize,
    ) -> usize {
        let name = quoted(name);
        let (size, align, offset) = (size * 8, align * 8, offset * 8);
        self.node(format!("!DIDerivedType(tag: DW_TAG_member, name: \"{name}\", scope: !{scope}, baseType: !{base}, size: {size}, align: {align}, offset: {offset})"))
    }

    fn structure_type(
        &mut self,
        name: &str,
        bits: usize,
        align: usize,
        members: &[usize],
    ) -> String {
        let name = quoted(name);
        let elements = self.tuple(members.iter().copied().map(Some));
        format!(
            "distinct !DICompositeType(tag: DW_TAG_structure_type, name: \"{name}\", size: {bits}, align: {align}, elements: !{elements})"
        )
    }
}

fn metadata_ref(id: Option<usize>) -> String {
    id.map_or_else(|| "null".into(), |id| format!("!{id}"))
}

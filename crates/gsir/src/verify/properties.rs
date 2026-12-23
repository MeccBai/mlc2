//! Prove Copy and Send without instantiating a partially bound unit.
use super::*;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq)]
pub enum Property {
    Copy,
    Send,
}

pub struct Template<B, M> {
    pub bindings: B,
    pub members: M,
    pub no_send: bool,
}

pub trait Properties: TypeSystem {
    fn concrete_property(&self, property: Property, ty: Self::Type) -> bool;
    fn abstract_template(
        &self,
        ty: Self::Type,
    ) -> Option<
        Template<impl Iterator<Item = (Self::Id, Self::Type)>, impl Iterator<Item = Self::Type>>,
    >;

    fn sendable(&self, ty: Self::Type) -> bool {
        self.property(Property::Send, ty, &HashMap::new(), &mut HashSet::new())
    }

    fn sendable_bound(&self, ty: Self::Type, bindings: &HashMap<Self::Id, Self::Type>) -> bool {
        let properties = bindings
            .iter()
            .map(|(&id, &t)| (id, self.sendable(t)))
            .collect();
        self.property(Property::Send, ty, &properties, &mut HashSet::new())
    }

    fn copyable(&self, ty: Self::Type) -> bool {
        self.property(Property::Copy, ty, &HashMap::new(), &mut HashSet::new())
    }
    fn property(
        &self,
        property: Property,
        ty: Self::Type,
        params: &HashMap<Self::Id, bool>,
        active: &mut HashSet<Self::Type>,
    ) -> bool {
        if self.empty(ty) {
            return true;
        }
        if !active.insert(ty) {
            return false;
        }
        let result = match self.shape(ty) {
            Shape::Generic { id, .. } => params.get(&id).copied().unwrap_or_else(|| {
                self.summary(ty).is_some_and(|summary| match property {
                    Property::Copy => summary.copyable(),
                    Property::Send => summary.sendable(),
                })
            }),
            Shape::Reference { base, .. } if property == Property::Send => {
                self.property(property, base, params, active)
            }
            Shape::List(element) => self.property(property, element, params, active),
            Shape::Pack(ts) => ts
                .iter()
                .all(|&t| self.property(property, t, params, active)),
            Shape::Application(_) => {
                if let Some(mut template) = self.abstract_template(ty) {
                    let bindings = template
                        .bindings
                        .map(|(id, arg)| (id, self.property(property, arg, params, active)))
                        .collect();
                    !(property == Property::Send && template.no_send)
                        && template
                            .members
                            .all(|member| self.property(property, member, &bindings, active))
                } else {
                    self.concrete_property(property, ty)
                }
            }
            _ => self.concrete_property(property, ty),
        };
        active.remove(&ty);
        result
    }
}

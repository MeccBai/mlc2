use crate::{SourceSummary, TypeIndex};
use mlc_syntax::parser::out::{TempParam, TempType};
use serde::{Deserialize, Serialize};

pub use crate::Marks;

#[derive(Serialize, Deserialize)]
#[serde(remote = "SourceSummary")]
struct Slots {
    writes: Vec<(usize, usize)>,
    inputs: Vec<Marks>,
    output: Marks,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Contract(#[serde(with = "Slots")] SourceSummary);
impl AsRef<SourceSummary> for Contract {
    fn as_ref(&self) -> &SourceSummary {
        &self.0
    }
}
impl std::ops::Deref for Contract {
    type Target = SourceSummary;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl std::ops::DerefMut for Contract {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Contract {
    pub fn new<'a>(params: impl Iterator<Item = &'a TempType>, ret: Option<&TempType>) -> Self {
        Self::build(params.map(TempType::slot_marks), ret)
    }
    pub fn signature(
        writes: &[(usize, usize)],
        params: &[TempParam],
        ret: Option<&TempType>,
        receiver: Option<Option<(usize, u32)>>,
    ) -> Self {
        let mut contract = Self::build(
            receiver
                .into_iter()
                .map(|slot| slot.into_iter().collect())
                .chain(
                    params
                        .iter()
                        .map(|p| p.ty.as_ref().map(|t| t.0.slot_marks()).unwrap_or_default()),
                ),
            ret,
        );
        contract.writes = writes.to_vec();
        contract
    }

    fn build(inputs: impl Iterator<Item = Marks>, ret: Option<&TempType>) -> Self {
        Self(SourceSummary::new(
            inputs,
            ret.map(TempType::slot_marks).unwrap_or_default(),
        ))
    }
    pub fn fits<M: crate::Model<TypeIndex = TypeIndex>>(
        &self,
        expected: &Self,
        params: impl Iterator<Item = Option<TypeIndex>>,
        result: Option<TypeIndex>,
        types: &(impl crate::Lookup<M> + ?Sized),
    ) -> bool {
        self.0.fits::<M>(&expected.0, params, result, types)
    }
}
#[test]
fn contract_wire_format_keeps_source_slots() {
    let signature = Contract(SourceSummary::new([vec![(0, 5)]].into_iter(), vec![(0, 5)]));
    let value = serde_json::json!({"writes":[], "inputs": [[[0, 0]]], "output": [[0, 0]]});
    assert_eq!(serde_json::to_value(&signature).unwrap(), value);
    assert_eq!(
        serde_json::from_value::<Contract>(value).unwrap(),
        signature
    );
}

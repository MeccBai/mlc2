use mlc_gsir::{
    Region,
    flow::{Event, Place},
    scopes::Flow,
};
#[test]
fn joining_a_conditional_move_preserves_the_outer_binding() {
    let mut flow = Flow::<u32>::default();
    flow.declare("item", 7);
    let place = Place::root(flow.binding("item").unwrap());
    flow.begin(Region::Branch);
    flow.declare("inside", 8);
    flow.graph.emit(Event::Read {
        place: place.clone(),
        consume: true,
        span: (1..2).into(),
    });
    flow.leave();
    flow.branch(false);
    assert_eq!(flow.local("item"), Some(&7));
    assert_eq!(flow.local("inside"), None);
    let span = (4..5).into();
    flow.graph.emit(Event::Read {
        place: place.clone(),
        consume: false,
        span,
    });
    assert_eq!(flow.graph.conflicts(), vec![(place, span)]);
}

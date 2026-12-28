//! Optional differential instrumentation for the forward solver.
use super::*;
use std::time::Instant;

#[derive(Default)]
pub(super) struct Stats {
    pub(super) facts: usize,
    pub(super) visits: usize,
    edges: usize,
    mask_items: usize,
}
impl Stats {
    pub(super) fn record(&mut self, state: &State) {
        self.edges += 1;
        self.mask_items += state
            .tails
            .iter()
            .map(|e| e.possible.as_ref().unwrap().size())
            .sum::<usize>();
    }
}

pub(super) fn measure(
    mode: &str,
    run: impl Fn(Solver) -> Result<Trace, SafetyError>,
) -> Result<Trace, SafetyError> {
    let solver = match mode {
        "cold" => Solver::Cold,
        "warm" => Solver::Warm,
        "queue" | "compare" => Solver::Queue,
        _ => panic!("MLC_LOOP_STUDY expects cold, warm, queue or compare"),
    };
    let start = Instant::now();
    let trace = run(solver)?;
    let time = start.elapsed();
    if trace.stats.edges != 0 {
        eprintln!(
            "loop-study {mode} {} {} {} {} {}",
            trace.stats.edges,
            trace.stats.mask_items,
            time.as_nanos(),
            trace.stats.facts,
            trace.stats.visits
        );
        if mode == "compare" {
            for solver in [Solver::Cold, Solver::Warm] {
                let baseline = run(solver)?;
                assert!(
                    trace.generations == baseline.generations,
                    "generation mappings differ"
                );
                assert!(trace.loans == baseline.loans, "loan identities differ");
                for (e, node) in &trace.nodes {
                    let old = &baseline.nodes[e];
                    assert!(node.result == old.result, "results differ {e:?}");
                    assert!(node.effects == old.effects, "effects differ {e:?}");
                    assert!(node.prev == old.prev, "edges differ {e:?}");
                }
                assert_eq!(trace.nodes.len(), baseline.nodes.len());
            }
        }
    }
    Ok(trace)
}

//! Terminal-only progress; summaries remain readable when output is redirected.
use colored::Colorize;
use mlc_builder::schedule::NodeResult;
use std::{
    io::{self, IsTerminal, Write},
    sync::{Arc, Mutex, MutexGuard},
    time::Instant,
};

#[derive(Clone)]
pub(super) struct Progress {
    state: Arc<Mutex<State>>,
    started: Instant,
    operation: Option<&'static str>,
    terminal: bool,
    pub(super) multiple_targets: bool,
}

#[derive(Default)]
struct State {
    stage: &'static str,
    done: usize,
    total: usize,
    hits: usize,
    checks: usize,
    declarations: usize,
    links: usize,
    link_hits: usize,
    changed: usize,
    unchanged: usize,
}

impl Progress {
    pub fn new(operation: Option<&'static str>) -> Self {
        Self {
            state: Arc::new(Mutex::new(State::default())),
            started: Instant::now(),
            operation,
            multiple_targets: false,
            terminal: !crate::output::enabled()
                && operation.is_some()
                && io::stderr().is_terminal(),
        }
    }

    pub fn for_targets(&self) -> Self {
        Self {
            multiple_targets: true,
            terminal: false,
            ..self.clone()
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn stage(&self, stage: &'static str, total: usize) {
        if self.multiple_targets {
            return;
        }
        let mut state = self.state();
        state.stage = stage;
        state.done = 0;
        state.total = total;
        self.draw(&state);
    }

    pub fn advance(&self) {
        if self.multiple_targets {
            return;
        }
        let mut state = self.state();
        state.done += 1;
        self.draw(&state);
    }

    pub fn target_finished(&self, artifact: Option<&std::path::Path>) {
        let mut state = self.state();
        if let Some(artifact) = artifact {
            self.erase_line();
            crate::output::info(format!(
                "{} {}",
                "Built".bright_green(),
                artifact.display().to_string().underline()
            ));
            if self.terminal {
                let _ = io::stdout().flush();
            }
        }
        state.done += 1;
        self.draw(&state);
    }

    pub fn node(&self, result: &NodeResult) {
        let mut state = self.state();
        match result {
            NodeResult::Cached(_) => {
                state.checks += 1;
                state.hits += 1;
            }
            NodeResult::Built(_) => state.checks += 1,
            NodeResult::Declaration(_) | NodeResult::Builtin => state.declarations += 1,
            NodeResult::Failed { .. } | NodeResult::Blocked { .. } => (),
        }
        if !self.multiple_targets {
            state.done += 1;
            self.draw(&state);
        }
    }

    pub fn reused(&self, objects: usize, declarations: usize) {
        let mut state = self.state();
        state.checks += objects;
        state.hits += objects;
        state.declarations += declarations;
        state.links += 1;
        state.link_hits += 1;
    }

    pub fn object(&self, hit: bool) {
        let mut state = self.state();
        state.checks += 1;
        state.hits += usize::from(hit);
    }

    pub fn link(&self, hit: bool) {
        let mut state = self.state();
        state.links += 1;
        state.link_hits += usize::from(hit);
    }

    #[allow(dead_code)] // Formatting and compilation use separate executables.
    pub fn formatted(&self, changed: bool) {
        let mut state = self.state();
        if changed {
            state.changed += 1;
        } else {
            state.unchanged += 1;
        }
    }

    fn draw(&self, state: &State) {
        if !self.terminal {
            return;
        }
        let filled = if state.total == 0 {
            0
        } else {
            (state.done.min(state.total) * 20) / state.total
        };
        let message = if state.total == 0 {
            format!("[--------------------] {}", state.stage)
        } else {
            format!(
                "[{}{}] {:>4}/{:<4} {}",
                "#".repeat(filled),
                "-".repeat(20 - filled),
                state.done,
                state.total,
                state.stage
            )
        };
        let _ = write!(io::stderr().lock(), "\r{message:<72}");
        let _ = io::stderr().flush();
    }

    pub fn clear(&self) {
        let guard = self.state();
        if !guard.stage.is_empty() {
            self.erase_line();
        }
    }

    fn erase_line(&self) {
        if self.terminal {
            let _ = write!(io::stderr().lock(), "\r{:72}\r", "");
            let _ = io::stderr().flush();
        }
    }

    pub fn finish(&self, success: bool) {
        if crate::output::enabled() {
            return;
        }
        let Some(operation) = self.operation else {
            return;
        };
        self.clear();
        let state = self.state();
        let status = if success {
            &"completed".green()
        } else {
            &"failed".red()
        };
        let mut summary = format!(
            "{} {status} in {}.",
            operation.bright_yellow(),
            format!("{:.3}", self.started.elapsed().as_secs_f64()).underline()
        );
        if operation == "Build" || operation == "Setup" {
            let obj_hit_rate = {
                let whole = state.hits == state.checks;
                let rate = if whole {
                    rate(state.hits, state.checks).green()
                } else {
                    rate(state.hits, state.checks).yellow()
                };
                let detail_num = if whole {
                    format!("{}/{}", state.hits, state.checks).green()
                } else {
                    format!("{}/{}", state.hits, state.checks).yellow()
                };
                format!("{} ({})", rate, detail_num)
            };

            let link_hit_rate = {
                let whole = state.link_hits == state.links;
                let rate = if whole {
                    rate(state.link_hits, state.links).green()
                } else {
                    rate(state.link_hits, state.links).yellow()
                };
                let detail_num = if whole {
                    format!("{}/{}", state.link_hits, state.links).green()
                } else {
                    format!("{}/{}", state.link_hits, state.links).yellow()
                };
                format!("{} ({})", rate, detail_num)
            };

            summary.push_str(&format!(
                "\n{}: {},{}: {}; {}: {}.",
                "Cache hits".bright_green(),
                obj_hit_rate,
                "links reused".bright_green(),
                link_hit_rate,
                "Declarations".bright_yellow(),
                state.declarations
            ));
        /*
        summary.push_str(&format!(
            "\n{}: {} ({}/{}); {}: {}/{}; declarations: {}.",
            "Cache hits".bright_green(),
            rate(state.hits, state.checks).yellow(),
            state.hits,
            state.checks,
            "links reused".bright_green(),
            state.link_hits,
            state.links,
            state.declarations
        ));
        */
        } else {
            summary.push_str(&format!(
                " {} changed, {} unchanged.",
                state.changed, state.unchanged
            ));
        }
        if success {
            println!("{summary}");
        } else {
            eprintln!("{summary}");
        }
    }
}

fn rate(hits: usize, checks: usize) -> String {
    if checks == 0 {
        "N/A".into()
    } else {
        format!("{:.1}%", hits as f64 * 100.0 / checks as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rates_have_an_explicit_empty_denominator() {
        assert_eq!(rate(0, 0), "N/A");
        assert_eq!(rate(0, 2), "0.0%");
        assert_eq!(rate(1, 2), "50.0%");
        assert_eq!(rate(2, 2), "100.0%");
    }
}

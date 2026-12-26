//! Split only between declarations. The ordered reduction owns all file-wide state.
use super::{
    ParseError, TempModule, boundaries, documentation::DocPool, finish, parse_filtered, parse_items,
};
use crate::{lexer::Lexed, stack};
use rayon::prelude::*;
use std::ops::Range;

// Amortize Chumsky parser construction. These are sizing heuristics, not syntax limits.
const MIN_TOKENS: usize = 4096;
const PACKS_PER_WORKER: usize = 4;

fn packages(len: usize, workers: usize, cuts: &[usize]) -> Vec<Range<usize>> {
    let target = len.div_ceil(workers * PACKS_PER_WORKER).max(MIN_TOKENS);
    let mut start = 0;
    let mut ranges = Vec::new();
    for (left, right) in cuts
        .iter()
        .copied()
        .zip(cuts.iter().copied().skip(1).chain([len]))
    {
        // Isolate a large declaration even if the preceding package is short.
        if left - start >= target || right - left >= target {
            ranges.push(start..left);
            start = left;
        }
    }
    ranges.push(start..len);
    ranges
}

/// Uses the current build pool only. Inclusion and document binding run on the
/// caller once, after every package has parsed without diagnostics.
pub fn parse_filtered_parallel<'a>(
    lexed: &'a Lexed,
    source_len: usize,
    include: impl Fn(&[String]) -> Result<bool, String>,
) -> (Option<TempModule>, DocPool, Vec<ParseError<'a>>) {
    let tokens = &lexed.tokens;
    if tokens.len() >= MIN_TOKENS * 2
        && rayon::current_thread_index().is_some()
        && rayon::current_num_threads() > 1
        && let Some(parts) = parse_packages(lexed, source_len)
    {
        return finish(Some(parts.into_iter().flatten()), Vec::new(), include);
    }
    // A local end-of-input is speculative. Only a full parse may diagnose it.
    parse_filtered(tokens, source_len, include)
}

fn parse_packages(
    lexed: &Lexed,
    source_len: usize,
) -> Option<Vec<Vec<super::glob::DocumentedItem>>> {
    let tokens = &lexed.tokens;
    let cuts = boundaries::cut_points(tokens, &lexed.blocks);
    if cuts.is_empty() {
        return None;
    }
    let ranges = packages(tokens.len(), rayon::current_num_threads(), &cuts);
    let file = stack::current_source();
    let parts: Vec<_> = ranges
        .into_par_iter()
        .map(|range| {
            let end = tokens
                .get(range.end)
                .map_or(source_len, |token| token.1.start);
            stack::with_source(&file, || {
                let (items, errors) = parse_items(&tokens[range], end);
                if errors.is_empty() { items } else { None }
            })
        })
        .collect();
    parts.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_packages_parse_without_whole_file_replay() {
        let text = "func run(){return 1;}".repeat(1024);
        let lexed = crate::lexer::tokenize(&text).unwrap();
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(2)
            .build()
            .unwrap();
        let parts = pool.install(|| parse_packages(&lexed, text.len())).unwrap();
        assert!(parts.len() > 1);
        assert_eq!(parts.iter().map(Vec::len).sum::<usize>(), 1024);
    }

    #[test]
    fn packs_by_token_count_without_splitting_a_large_declaration() {
        let cuts = [1500, 3000, 16000, 18000, 20500];
        assert_eq!(
            packages(24000, 2, &cuts),
            [0..3000, 3000..16000, 16000..20500, 20500..24000]
        );
        assert_eq!(packages(24000, 2, &[]), [0..24000]);
    }

    #[test]
    fn scales_package_budget_with_pool_width() {
        let cuts: Vec<_> = (1..64).map(|i| i * MIN_TOKENS).collect();
        for workers in [2, 4, 8] {
            let ranges = packages(64 * MIN_TOKENS, workers, &cuts);
            assert_eq!(ranges.len(), workers * PACKS_PER_WORKER);
            assert!(ranges.windows(2).all(|r| r[0].end == r[1].start));
        }
    }
}

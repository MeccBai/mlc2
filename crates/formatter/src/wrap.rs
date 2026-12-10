use crate::{
    hints::Wrap,
    layout::Action,
    render::{kind, space_before},
};
use mlc_syntax::lexer::Lexed;
use std::ops::Range;

pub(super) const WIDTH: usize = 32;

pub(super) fn simple_width(source: &str, lexed: &Lexed, range: Range<usize>) -> usize {
    let mut previous = None;
    let mut width = 0;
    for (token, span) in &lexed.tokens[range] {
        let token = kind(token);
        width += usize::from(space_before(previous.as_ref(), &token));
        width += source[span.into_range()].chars().count();
        previous = Some(token);
    }
    width
}

pub(super) fn apply(source: &str, lexed: &Lexed, wraps: &mut [Wrap], actions: &mut [Action]) {
    let mut widths = vec![0];
    let mut gaps = vec![];
    let mut previous = None;
    for ((token, span), action) in lexed.tokens.iter().zip(actions.iter()) {
        let token = kind(token);
        let tight = actions
            .get(gaps.len().wrapping_sub(1))
            .is_some_and(|prev| prev.tight_after);
        let gap =
            usize::from(!action.tight_before && !tight && space_before(previous.as_ref(), &token));
        gaps.push(gap);
        widths.push(widths.last().unwrap() + gap + source[span.into_range()].chars().count());
        previous = Some(token);
    }
    let width = |start, end| widths[end] - widths[start] - gaps[start];
    // Lay out outer chains first so their nested prefixes see existing breaks.
    wraps.sort_by_key(|wrap| (wrap.start, std::cmp::Reverse(wrap.end)));
    for wrap in wraps {
        let mut start = wrap.start;
        let mut first = None;
        while start < wrap.end {
            let end = (start + 1..wrap.end)
                .find(|&index| actions[index].line)
                .unwrap_or(wrap.end);
            if width(start, end) <= WIDTH {
                start = end;
                continue;
            }
            let mut candidates = wrap
                .breaks
                .iter()
                .copied()
                .filter(|&index| start < index && index < end);
            let Some(next) = candidates.next() else {
                start = end;
                continue;
            };
            let at = if width(start, next) > WIDTH {
                next
            } else {
                candidates
                    .take_while(|&index| width(start, index) <= WIDTH)
                    .last()
                    .unwrap_or(next)
            };
            if first.is_none() {
                first = Some(at);
            }
            actions[at].line = true;
            start = at;
        }
        if let Some(first) = first {
            actions[first - 1].indent_after += 1;
            if let Some(after) = actions.get_mut(wrap.end) {
                after.indent_before += 1;
            }
        }
    }
}

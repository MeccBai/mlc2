//! Symbolic spreads leave the prefixes and suffixes of two sequences aligned.
//! If all spreads must be empty, even the intervening positions are known.
pub(super) struct Positions {
    len: usize,
    spreads: Vec<usize>,
    anchored_end: bool,
}

impl Positions {
    pub(super) fn new(len: usize, spreads: impl Iterator<Item = usize>) -> Self {
        Self {
            len,
            spreads: spreads.collect(),
            anchored_end: true,
        }
    }

    pub(super) fn exact(len: usize) -> Self {
        Self::new(len, std::iter::empty())
    }

    pub(super) fn minimum(&self) -> usize {
        self.len - self.spreads.len()
    }
    pub(super) fn fixed(&self) -> bool {
        self.spreads.is_empty()
    }
    fn prefix(&self) -> usize {
        self.spreads.first().copied().unwrap_or(self.len)
    }
    fn suffix(&self) -> usize {
        self.spreads.last().map_or(self.len, |i| self.len - i - 1)
    }

    /// Supplying or omitting an environment gives two possible ends.
    pub(super) fn prefix_only(mut self) -> Self {
        self.anchored_end = false;
        self
    }

    pub(super) fn index(&self, i: usize, expected: &Self) -> Option<usize> {
        if i < self.prefix().min(expected.prefix()) {
            return Some(i);
        }
        if !expected.anchored_end || self.fixed() && expected.fixed() {
            return None;
        }
        let from_end = self.len - i;
        if from_end <= self.suffix().min(expected.suffix()) {
            return Some(expected.len - from_end);
        }
        if expected.fixed() && self.minimum() == expected.len {
            // The source spreads cannot contribute any values.
            return self
                .spreads
                .binary_search(&i)
                .err()
                .map(|before| i - before);
        }
        if self.fixed() && expected.minimum() == self.len {
            let mut index = i;
            for &spread in &expected.spreads {
                if spread > index {
                    break;
                }
                index += 1;
            }
            return Some(index);
        }
        None
    }
}

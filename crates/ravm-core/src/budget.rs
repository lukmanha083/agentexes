//! Reductions: the unit in which work is counted (specification §9).
//!
//! Anything whose work depends on the size of its input takes a [`Budget`],
//! charges it as it goes, and returns [`Step::Paused`] when the budget is
//! used up. Calling it again with a fresh budget continues where it stopped.

/// Reductions left to spend.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    left: u64,
    /// What has been charged beyond what there was.
    over: u64,
}

impl Budget {
    /// A budget of `reductions`.
    #[must_use]
    pub fn new(reductions: u64) -> Self {
        Self {
            left: reductions,
            over: 0,
        }
    }

    /// A budget that does not run out in practice. For tools and tests.
    #[must_use]
    pub fn unlimited() -> Self {
        Self {
            left: u64::MAX,
            over: 0,
        }
    }

    /// Reductions not yet spent.
    #[must_use]
    pub fn left(self) -> u64 {
        self.left
    }

    /// Whether nothing is left. Work stops at the next point where it can.
    #[must_use]
    pub fn is_spent(self) -> bool {
        self.left == 0
    }

    /// What was charged beyond the budget. The work it stands for was
    /// done; who keeps a count over several budgets, as a shard does of a
    /// turn, adds it.
    #[must_use]
    pub fn overdrawn(self) -> u64 {
        self.over
    }

    /// Spends `reductions`. Work already started is finished and charged in
    /// full, so the last charge may be for more than was left; the budget
    /// then stands at zero, and the rest is kept as overdrawn.
    pub fn charge(&mut self, reductions: u64) {
        match self.left.checked_sub(reductions) {
            Some(left) => self.left = left,
            None => {
                self.over = self.over.saturating_add(reductions - self.left);
                self.left = 0;
            }
        }
    }
}

/// Where an operation that can stop has got to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step<T> {
    /// It finished, with this result.
    Done(T),
    /// The budget ran out. Call again to continue.
    Paused,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charging_stops_at_zero() {
        let mut budget = Budget::new(5);
        assert!(!budget.is_spent());
        budget.charge(3);
        assert_eq!(budget.left(), 2);
        budget.charge(10);
        assert_eq!(budget.left(), 0);
        assert!(budget.is_spent());
        assert!(!Budget::unlimited().is_spent());
        assert!(Budget::new(0).is_spent());
    }
}

//! The step counter that bounds a run.

/// Counts steps against a fixed maximum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    max: u32,
    used: u32,
}

/// Returned by [`Budget::tick`] when no steps remain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exhausted;

impl Budget {
    /// A budget of `max` steps.
    pub fn new(max: u32) -> Budget {
        Budget { max, used: 0 }
    }

    /// Takes one step and returns its 1-based number, or [`Exhausted`] when
    /// `max` steps have already been taken.
    pub fn tick(&mut self) -> Result<u32, Exhausted> {
        if self.used >= self.max {
            return Err(Exhausted);
        }
        self.used += 1;
        Ok(self.used)
    }

    /// Steps taken so far.
    pub fn used(&self) -> u32 {
        self.used
    }

    /// The maximum number of steps.
    pub fn max(&self) -> u32 {
        self.max
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_up_to_max_then_stops() {
        let mut budget = Budget::new(2);
        assert_eq!(budget.tick(), Ok(1));
        assert_eq!(budget.tick(), Ok(2));
        assert_eq!(budget.tick(), Err(Exhausted));
        assert_eq!(budget.tick(), Err(Exhausted));
        assert_eq!(budget.used(), 2);
    }

    #[test]
    fn zero_budget_allows_nothing() {
        assert_eq!(Budget::new(0).tick(), Err(Exhausted));
    }
}

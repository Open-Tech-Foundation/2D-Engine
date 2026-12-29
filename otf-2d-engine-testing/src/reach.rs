//! How many of a fuzz target's inputs get as far as what it tests.
//!
//! A target whose inputs are nearly all refused at the door passes whatever
//! the code behind the door does. So each counts its inputs, and fails when
//! too few came through. What counts is said at each target.

use std::cell::Cell;

/// The least share of a target's inputs, in percent, that must reach what it
/// tests.
pub const LEAST_PERCENT: u32 = 20;

/// Counts a fuzz target's inputs.
#[derive(Debug)]
pub struct Reach {
    target: &'static str,
    inputs: Cell<u32>,
    reached: Cell<u32>,
}

impl Reach {
    /// No inputs yet for the target of this name.
    pub fn new(target: &'static str) -> Reach {
        Reach {
            target,
            inputs: Cell::new(0),
            reached: Cell::new(0),
        }
    }

    /// One more input, and whether it got as far as what is tested.
    pub fn input(&self, reached: bool) {
        self.inputs.set(self.inputs.get() + 1);
        self.reached.set(self.reached.get() + u32::from(reached));
    }

    /// The share that got there, in whole percent.
    pub fn percent(&self) -> u32 {
        (self.reached.get() * 100)
            .checked_div(self.inputs.get())
            .unwrap_or(0)
    }

    /// Prints the reach (`cargo test -- --nocapture`) and fails the target if
    /// it is under [`LEAST_PERCENT`].
    #[track_caller]
    pub fn check(&self) {
        let (reached, inputs) = (self.reached.get(), self.inputs.get());
        let percent = self.percent();
        println!("reach: {}: {reached}/{inputs}, {percent}%", self.target);
        assert!(
            percent >= LEAST_PERCENT,
            "{}: {reached} of {inputs} inputs reached what it tests; {LEAST_PERCENT}% must",
            self.target
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fifth_is_enough() {
        let reach = Reach::new("enough");
        for i in 0..10 {
            reach.input(i < 2);
        }
        assert_eq!(reach.percent(), 20);
        reach.check();
    }

    #[test]
    #[should_panic(expected = "19 of 100 inputs reached")]
    fn less_fails_the_target() {
        let reach = Reach::new("too few");
        for i in 0..100 {
            reach.input(i < 19);
        }
        reach.check();
    }

    #[test]
    #[should_panic(expected = "0 of 0 inputs reached")]
    fn a_target_that_ran_nothing_fails() {
        Reach::new("none").check();
    }
}

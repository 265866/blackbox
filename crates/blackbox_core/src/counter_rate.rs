/// The rate of a monotonic counter between two reads, such as joules into watts or seconds busy
/// into a share of the time.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct CounterRate {
    previous: Option<CounterRead>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct CounterRead {
    counter: f64,
    seconds: f64,
}

impl CounterRate {
    /// Takes the counter's value at the timestamp `seconds` and returns its change per second
    /// since the read before.
    ///
    /// Returns `None` on the first read, when the timestamp didn't move forward (a library that
    /// limits how often it updates returns the same read twice), when the counter went
    /// backwards (it was reset or wrapped), and when either number isn't finite. Each of those
    /// starts over from this read.
    pub(crate) fn update(&mut self, counter: f64, seconds: f64) -> Option<f64> {
        if !counter.is_finite() || !seconds.is_finite() {
            self.previous = None;
            return None;
        }
        let current = CounterRead { counter, seconds };
        let previous = self.previous.replace(current)?;
        let elapsed = current.seconds - previous.seconds;
        let change = current.counter - previous.counter;
        if elapsed <= 0.0 {
            if elapsed == 0.0 && change == 0.0 {
                self.previous = Some(previous);
            }
            return None;
        }
        (change >= 0.0).then_some(change / elapsed)
    }
}

#[cfg(test)]
mod tests {
    use super::CounterRate;

    #[test]
    fn the_first_read_has_no_rate() {
        let mut rate = CounterRate::default();
        assert_eq!(rate.update(10.0, 1.0), None, "nothing to compare with");
    }

    #[test]
    fn steady_reads_give_the_change_per_second() {
        let mut rate = CounterRate::default();
        assert_eq!(rate.update(100.0, 10.0), None, "first read");
        let first = rate.update(105.0, 10.1).expect("second read has a rate");
        assert!((first - 50.0).abs() < 1e-9, "5 J in 0.1 s, got {first}");
        let next = rate.update(110.0, 10.2).expect("third read has a rate");
        assert!((next - 50.0).abs() < 1e-9, "5 J in 0.1 s again, got {next}");
    }

    #[test]
    fn a_repeated_read_keeps_the_earlier_one() {
        let mut rate = CounterRate::default();
        assert_eq!(rate.update(100.0, 10.0), None, "first read");
        assert_eq!(
            rate.update(100.0, 10.0),
            None,
            "the library returned the same read"
        );
        let next = rate
            .update(104.0, 10.2)
            .expect("the rate spans both intervals");
        assert!((next - 20.0).abs() < 1e-9, "4 J in 0.2 s, got {next}");
    }

    #[test]
    fn a_counter_that_goes_backwards_starts_over() {
        let mut rate = CounterRate::default();
        assert_eq!(rate.update(100.0, 10.0), None, "first read");
        assert_eq!(rate.update(3.0, 10.1), None, "the counter was reset");
        let next = rate.update(8.0, 10.2).expect("counts from the reset");
        assert!((next - 50.0).abs() < 1e-9, "5 J in 0.1 s, got {next}");
    }

    #[test]
    fn a_timestamp_that_goes_backwards_starts_over() {
        let mut rate = CounterRate::default();
        assert_eq!(rate.update(100.0, 10.0), None, "first read");
        assert_eq!(rate.update(101.0, 9.0), None, "the clock went backwards");
        let next = rate
            .update(102.0, 9.5)
            .expect("counts from the earlier time");
        assert!((next - 2.0).abs() < 1e-9, "1 J in 0.5 s, got {next}");
    }

    #[test]
    fn a_counter_that_moves_while_time_does_not_is_dropped() {
        let mut rate = CounterRate::default();
        assert_eq!(rate.update(100.0, 10.0), None, "first read");
        assert_eq!(rate.update(101.0, 10.0), None, "no time passed");
        let next = rate
            .update(103.0, 10.5)
            .expect("counts from the read with the new counter");
        assert!((next - 4.0).abs() < 1e-9, "2 J in 0.5 s, got {next}");
    }

    #[test]
    fn numbers_that_are_not_finite_start_over() {
        let mut rate = CounterRate::default();
        assert_eq!(rate.update(100.0, 10.0), None, "first read");
        assert_eq!(rate.update(f64::NAN, 10.1), None, "not a number");
        assert_eq!(rate.update(110.0, 10.2), None, "the read after starts over");
        assert_eq!(rate.update(111.0, f64::INFINITY), None, "an infinite time");
    }
}

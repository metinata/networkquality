//! Small statistics helpers for the measurement and the diagnosis.
//!
//! All functions take latencies or rates as `f64` and return `None` for an
//! empty input, so callers must decide what "no data" means for them.

/// Arithmetic mean.
pub fn mean(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    Some(values.iter().sum::<f64>() / values.len() as f64)
}

/// Population standard deviation (divides by `n`, not `n - 1`).
///
/// The stability test of the responsiveness draft (§5.4) compares the
/// standard deviation of the last MAD values with a share of the current
/// value. It does not say which estimator to use; with only four values the
/// population form is the natural reading and it is what other
/// implementations use.
pub fn std_dev(values: &[f64]) -> Option<f64> {
    let m = mean(values)?;
    let var = values.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / values.len() as f64;
    Some(var.sqrt())
}

/// Single-sided trimmed mean: drops the largest `trim_percent` % of the
/// values (the worst latencies) and averages the rest.
///
/// The number of dropped values is `floor(n * trim_percent / 100)`, computed
/// with integers so that 5 % of 40 values is exactly 2 and 5 % of 10 values
/// is 0. At least one value is always kept.
pub fn trimmed_mean(values: &[f64], trim_percent: u32) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    let drop = (n * trim_percent.min(100) as usize) / 100;
    let keep = (n - drop).max(1);
    mean(&sorted[..keep])
}

/// Median; the mean of the two middle values for an even count.
pub fn median(values: &[f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    Some(if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    })
}

/// Nearest-rank percentile, `p` in `1..=100`: the smallest value such that at
/// least `p` % of the values are less than or equal to it.
pub fn percentile(values: &[f64], p: u32) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    let p = p.clamp(1, 100) as usize;
    let rank = (p * n).div_ceil(100).max(1);
    Some(sorted[rank - 1])
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn empty_inputs_have_no_statistics() {
        assert_eq!(mean(&[]), None);
        assert_eq!(std_dev(&[]), None);
        assert_eq!(trimmed_mean(&[], 5), None);
        assert_eq!(median(&[]), None);
        assert_eq!(percentile(&[], 90), None);
    }

    #[test]
    fn mean_and_population_std_dev() {
        assert_eq!(mean(&[1.0, 2.0, 3.0, 4.0]), Some(2.5));
        // Population variance of 2,4,4,4,5,5,7,9 is exactly 4.
        let v = [2.0, 4.0, 4.0, 4.0, 5.0, 5.0, 7.0, 9.0];
        assert_eq!(std_dev(&v), Some(2.0));
        assert_eq!(std_dev(&[7.0]), Some(0.0));
    }

    #[test]
    fn trimmed_mean_drops_only_the_largest_values() {
        // 20 values: 5 % is exactly one value, the 1000.
        let mut v: Vec<f64> = (1..=19).map(f64::from).collect();
        v.push(1000.0);
        assert_eq!(trimmed_mean(&v, 5), Some(10.0));
        // 10 values: 5 % rounds down to zero, nothing is dropped.
        let v: Vec<f64> = (1..=10).map(f64::from).collect();
        assert_eq!(trimmed_mean(&v, 5), Some(5.5));
        // 40 values: exactly two are dropped.
        let mut v = vec![10.0; 38];
        v.extend([500.0, 900.0]);
        assert_eq!(trimmed_mean(&v, 5), Some(10.0));
        // Order of the input does not matter.
        let v = [1000.0, 3.0, 1.0, 2.0];
        assert_eq!(trimmed_mean(&v, 25), Some(2.0));
        // Trimming everything still keeps one value.
        assert_eq!(trimmed_mean(&[5.0, 1.0], 100), Some(1.0));
    }

    #[test]
    fn median_of_odd_and_even_counts() {
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[4.0, 1.0, 3.0, 2.0]), Some(2.5));
    }

    #[test]
    fn nearest_rank_percentiles() {
        let v: Vec<f64> = (1..=10).map(f64::from).collect();
        assert_eq!(percentile(&v, 90), Some(9.0));
        assert_eq!(percentile(&v, 91), Some(10.0));
        assert_eq!(percentile(&v, 100), Some(10.0));
        assert_eq!(percentile(&v, 50), Some(5.0));
        assert_eq!(percentile(&v, 1), Some(1.0));
        assert_eq!(percentile(&[42.0], 90), Some(42.0));
    }

    proptest! {
        #[test]
        fn statistics_stay_within_the_range_of_the_data(
            v in prop::collection::vec(0.0f64..1e6, 1..200),
            trim in 0u32..=100,
            p in 1u32..=100,
        ) {
            let lo = v.iter().copied().fold(f64::INFINITY, f64::min);
            let hi = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
            let eps = 1e-6 * hi.max(1.0);
            for x in [mean(&v), trimmed_mean(&v, trim), median(&v), percentile(&v, p)] {
                let x = x.unwrap();
                prop_assert!(x >= lo - eps && x <= hi + eps);
            }
            prop_assert!(std_dev(&v).unwrap() >= 0.0);
            // Trimming the worst values can only lower the mean.
            prop_assert!(trimmed_mean(&v, trim).unwrap() <= mean(&v).unwrap() + eps);
        }

        #[test]
        fn percentiles_are_monotonic(v in prop::collection::vec(0.0f64..1e6, 1..100), a in 1u32..=100, b in 1u32..=100) {
            let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
            prop_assert!(percentile(&v, lo).unwrap() <= percentile(&v, hi).unwrap());
        }
    }
}

use std::fmt;

/// A signed evidence count.
///
/// Members of unordered Concepts and remembered experiences carry one, written
/// as the `x` coefficient. Remembering an experience again adds one, an
/// inverted member counts minus one, and `@-=` subtracts matching evidence from
/// an answer. Counts combine by exact integer addition, and an operation that
/// would leave the signed 64-bit range fails instead of rounding.
///
/// Answers read counts as probabilities. A value's probability is its share of
/// the positive evidence among the alternatives, and choice takes the most
/// probable value. A graded answer interpolates those shares across its
/// grades. The reading is the relative frequency of remembered evidence, not a
/// calibrated confidence.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Relevance {
    count: i64,
}

impl Relevance {
    /// No evidence. A member with this count disappears when its Concept is built.
    pub const EMPTY: Self = Self::new(0);

    /// One observation, the count of a member written without a prefix.
    pub const DEFAULT: Self = Self::new(1);

    /// Creates a value from a signed evidence count.
    pub const fn new(count: i64) -> Self {
        Self { count }
    }

    /// Returns the exact sum, or `None` when it exceeds the signed 64-bit range.
    pub fn checked_add(self, adder: Self) -> Option<Self> {
        self.count.checked_add(adder.count).map(Self::new)
    }

    /// Returns the exact difference, or `None` when it exceeds the signed 64-bit range.
    pub fn checked_sub(self, subber: Self) -> Option<Self> {
        self.count.checked_sub(subber.count).map(Self::new)
    }

    /// Returns the exact product, or `None` when it exceeds the signed 64-bit range.
    pub fn checked_mul(self, multiplier: Self) -> Option<Self> {
        self.count.checked_mul(multiplier.count).map(Self::new)
    }

    /// Returns the exact inverse, or `None` for the one unrepresentable negation.
    pub fn checked_neg(self) -> Option<Self> {
        self.count.checked_neg().map(Self::new)
    }

    /// Returns the signed evidence count.
    pub fn count(self) -> i64 {
        self.count
    }

    /// Returns whether this value carries no evidence.
    pub fn is_empty(self) -> bool {
        self.count == 0
    }
}

impl Default for Relevance {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// High-level epistemic classification of a [`BipolarEvidence`] count pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum EpistemicStatus {
    /// No observations yet (`pos == 0` and `neg == 0`).
    Unknown,
    /// Predominantly confirming observations (`pos > neg`, not conflicted).
    Supported,
    /// Predominantly refuting observations (`neg > pos`, not conflicted).
    Demoted,
    /// Balanced or substantially mixed confirming and refuting observations
    /// (`pos == neg > 0`, or `strength >= 4` with strictly more than 25% on each side).
    Conflicted,
}

impl EpistemicStatus {
    /// Returns the lowercase display label for this epistemic status.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Supported => "supported",
            Self::Demoted => "demoted",
            Self::Conflicted => "conflicted",
        }
    }
}

impl fmt::Display for EpistemicStatus {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// A two-component `(positive, negative)` evidence count pair.
///
/// Unlike a signed [`Relevance`] scalar, confirming (`pos`) and refuting (`neg`)
/// observations never cancel into zero: `(25, 25)` (`Conflicted`) remains
/// distinguishable from `(0, 0)` (`Unknown`).
///
/// `(BipolarEvidence, checked_add, checked_join)` forms an exact commutative
/// semiring:
/// - Addition (`checked_add`, identity [`Self::ZERO`] = `(0, 0)`) accumulates
///   independent evidence `(p1 + p2, n1 + n2)`.
/// - Noisy-AND join (`checked_join`, identity [`Self::ONE`] = `(1, 0)`)
///   combines conjunctive steps `(p1 * p2, (p1 + n1) * (p2 + n2) - p1 * p2)`.
///   A conjunctive chain succeeds only when every step succeeds, so two failing
///   steps `(0, 5)` and `(0, 5)` join to `(0, 25)` (`Demoted`) rather than
///   multiplying into positive `+25`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct BipolarEvidence {
    pos: u64,
    neg: u64,
}

impl BipolarEvidence {
    /// Additive identity: no confirming or refuting observations `(0, 0)`.
    pub const ZERO: Self = Self::new(0, 0);

    /// Multiplicative (join) identity: one confirming observation `(1, 0)`.
    pub const ONE: Self = Self::new(1, 0);

    /// One refuting observation `(0, 1)`.
    pub const NEGATIVE_ONE: Self = Self::new(0, 1);

    /// Creates a bipolar evidence pair from confirming (`pos`) and refuting (`neg`) counts.
    pub const fn new(pos: u64, neg: u64) -> Self {
        Self { pos, neg }
    }

    /// Creates a confirming-only evidence pair `(pos, 0)`.
    pub const fn positive(pos: u64) -> Self {
        Self { pos, neg: 0 }
    }

    /// Creates a refuting-only evidence pair `(0, neg)`.
    pub const fn negative(neg: u64) -> Self {
        Self { pos: 0, neg }
    }

    /// Lifts a signed [`Relevance`] scalar into bipolar evidence without cancellation.
    ///
    /// Positive counts become `(count, 0)`, zero becomes `(0, 0)`, and negative
    /// counts become `(0, |count|)`.
    pub const fn from_relevance(relevance: Relevance) -> Self {
        let count = relevance.count;
        if count >= 0 {
            Self::positive(count as u64)
        } else {
            Self::negative(count.unsigned_abs())
        }
    }

    /// Returns the confirming observation count.
    pub const fn pos(self) -> u64 {
        self.pos
    }

    /// Returns the refuting observation count.
    pub const fn neg(self) -> u64 {
        self.neg
    }

    /// Returns total observation weight `pos + neg`.
    pub const fn strength(self) -> u128 {
        self.pos as u128 + self.neg as u128
    }

    /// Returns the signed balance `pos - neg`.
    pub const fn net(self) -> i128 {
        self.pos as i128 - self.neg as i128
    }

    /// Returns whether both confirming and refuting counts are zero.
    pub const fn is_empty(self) -> bool {
        self.pos == 0 && self.neg == 0
    }

    /// Returns whether any refuting observations have been recorded (`neg > 0`).
    pub const fn has_negative(self) -> bool {
        self.neg > 0
    }

    /// Swaps confirming and refuting counts: `(pos, neg) -> (neg, pos)`.
    pub const fn invert(self) -> Self {
        Self { pos: self.neg, neg: self.pos }
    }

    /// Returns the exact additive sum `(p1 + p2, n1 + n2)`, or `None` on `u64` overflow.
    pub fn checked_add(self, other: Self) -> Option<Self> {
        Some(Self { pos: self.pos.checked_add(other.pos)?, neg: self.neg.checked_add(other.neg)? })
    }

    /// Returns the exact noisy-AND conjunctive join, or `None` on `u64` overflow.
    ///
    /// Computes `(p1 * p2, (p1 + n1) * (p2 + n2) - p1 * p2)` in exact 128-bit
    /// integer arithmetic before checking the 64-bit output bounds.
    pub fn checked_join(self, other: Self) -> Option<Self> {
        let p1 = u128::from(self.pos);
        let n1 = u128::from(self.neg);
        let p2 = u128::from(other.pos);
        let n2 = u128::from(other.neg);
        let pos = p1.checked_mul(p2)?;
        let total = (p1 + n1).checked_mul(p2 + n2)?;
        let neg = total - pos;
        Some(Self { pos: u64::try_from(pos).ok()?, neg: u64::try_from(neg).ok()? })
    }

    /// Scales this evidence by a signed [`Relevance`] adjustment factor.
    ///
    /// Positive factors multiply `(pos, neg)` by `factor`; negative factors
    /// invert `(pos, neg)` to `(neg, pos)` and multiply by `|factor|`; zero
    /// produces [`Self::ZERO`]. Returns `None` on `u64` overflow.
    pub fn scale_by_relevance(self, factor: Relevance) -> Option<Self> {
        let count = factor.count();
        if count == 0 {
            return Some(Self::ZERO);
        }
        let base = if count > 0 { self } else { self.invert() };
        let scale = count.unsigned_abs();
        Some(Self { pos: base.pos.checked_mul(scale)?, neg: base.neg.checked_mul(scale)? })
    }

    /// Classifies this evidence into one of the four epistemic states.
    pub const fn status(self) -> EpistemicStatus {
        if self.is_empty() {
            EpistemicStatus::Unknown
        } else {
            let min_side = if self.pos < self.neg { self.pos } else { self.neg };
            let strength = self.strength();
            if self.pos == self.neg || (strength >= 4 && (min_side as u128) * 4 > strength) {
                EpistemicStatus::Conflicted
            } else if self.pos > self.neg {
                EpistemicStatus::Supported
            } else {
                EpistemicStatus::Demoted
            }
        }
    }

    /// Returns the empirical confirmation rate `pos / (pos + neg)`, or `None`
    /// when no observations exist.
    pub fn raw_rate(self) -> Option<f64> {
        if self.is_empty() {
            None
        } else {
            Some(self.pos as f64 / self.strength() as f64)
        }
    }

    /// Returns the posterior Beta mean `(alpha0 + pos) / (alpha0 + beta0 + pos + neg)`.
    ///
    /// Standard uninformed uniform prior is `alpha0 = 1.0, beta0 = 1.0`.
    pub fn beta_mean(self, alpha0: f64, beta0: f64) -> f64 {
        let alpha = alpha0 + self.pos as f64;
        let beta = beta0 + self.neg as f64;
        let total = alpha + beta;
        if total > 0.0 {
            alpha / total
        } else {
            0.5
        }
    }

    /// Returns the posterior Beta variance `alpha * beta / (s^2 * (s + 1))`.
    pub fn beta_variance(self, alpha0: f64, beta0: f64) -> f64 {
        let alpha = alpha0 + self.pos as f64;
        let beta = beta0 + self.neg as f64;
        let total = alpha + beta;
        if total > 0.0 {
            (alpha * beta) / (total * total * (total + 1.0))
        } else {
            0.0
        }
    }

    /// Returns the Wilson score lower confidence bound for `z >= 0` (e.g.
    /// `z = 1.96` for 95% confidence), or `0.0` when empty.
    pub fn wilson_lcb(self, z: f64) -> f64 {
        if self.is_empty() {
            return 0.0;
        }
        let n = self.strength() as f64;
        let p = self.pos as f64 / n;
        let z = z.max(0.0);
        let z2 = z * z;
        let denom = 1.0 + z2 / n;
        let center = p + z2 / (2.0 * n);
        let margin = z * ((p * (1.0 - p) + z2 / (4.0 * n)) / n).sqrt();
        ((center - margin) / denom).clamp(0.0, 1.0)
    }
}

impl fmt::Display for BipolarEvidence {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "(+{}, -{})", self.pos, self.neg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bipolar_semiring_axioms_hold_exactly() {
        let samples = [
            BipolarEvidence::ZERO,
            BipolarEvidence::ONE,
            BipolarEvidence::NEGATIVE_ONE,
            BipolarEvidence::new(3, 0),
            BipolarEvidence::new(0, 5),
            BipolarEvidence::new(4, 2),
            BipolarEvidence::new(7, 7),
            BipolarEvidence::new(9, 1),
        ];

        for &a in &samples {
            assert_eq!(a.checked_add(BipolarEvidence::ZERO), Some(a));
            assert_eq!(BipolarEvidence::ZERO.checked_add(a), Some(a));
            assert_eq!(a.checked_join(BipolarEvidence::ONE), Some(a));
            assert_eq!(BipolarEvidence::ONE.checked_join(a), Some(a));
            assert_eq!(a.checked_join(BipolarEvidence::ZERO), Some(BipolarEvidence::ZERO));
            assert_eq!(BipolarEvidence::ZERO.checked_join(a), Some(BipolarEvidence::ZERO));

            for &b in &samples {
                assert_eq!(a.checked_add(b), b.checked_add(a));
                assert_eq!(a.checked_join(b), b.checked_join(a));

                for &c in &samples {
                    // Associativity of addition and join.
                    assert_eq!(a.checked_add(b).unwrap().checked_add(c), a.checked_add(b.checked_add(c).unwrap()));
                    assert_eq!(a.checked_join(b).unwrap().checked_join(c), a.checked_join(b.checked_join(c).unwrap()));
                    // Exact distributivity of join over addition.
                    assert_eq!(a.checked_add(b).unwrap().checked_join(c), a.checked_join(c).unwrap().checked_add(b.checked_join(c).unwrap()));
                }
            }
        }
    }

    #[test]
    fn noisy_and_prevents_double_negative_inversion() {
        let fail_a = BipolarEvidence::negative(5);
        let fail_b = BipolarEvidence::negative(5);
        let joined = fail_a.checked_join(fail_b).unwrap();
        assert_eq!(joined, BipolarEvidence::new(0, 25));
        assert_eq!(joined.status(), EpistemicStatus::Demoted);

        let reliable_a = BipolarEvidence::new(9, 1);
        let reliable_b = BipolarEvidence::new(9, 1);
        let joined_reliable = reliable_a.checked_join(reliable_b).unwrap();
        assert_eq!(joined_reliable, BipolarEvidence::new(81, 19));
        assert_eq!(joined_reliable.status(), EpistemicStatus::Supported);
    }

    #[test]
    fn epistemic_status_and_statistics_distinguish_unknown_from_conflicted() {
        let unknown = BipolarEvidence::ZERO;
        let conflicted = BipolarEvidence::new(25, 25);
        assert_eq!(unknown.status(), EpistemicStatus::Unknown);
        assert_eq!(conflicted.status(), EpistemicStatus::Conflicted);
        assert_eq!(unknown.raw_rate(), None);
        assert_eq!(conflicted.raw_rate(), Some(0.5));
        assert!((unknown.beta_mean(1.0, 1.0) - 0.5).abs() < 1e-12);
        assert!((conflicted.beta_mean(1.0, 1.0) - 0.5).abs() < 1e-12);
        assert!(conflicted.beta_variance(1.0, 1.0) < unknown.beta_variance(1.0, 1.0) / 10.0);
        assert_eq!(unknown.wilson_lcb(1.96), 0.0);
        assert!(conflicted.wilson_lcb(1.96) > 0.35);
    }

    #[test]
    fn checked_operations_report_overflow_instead_of_wrapping() {
        assert_eq!(BipolarEvidence::positive(u64::MAX).checked_add(BipolarEvidence::ONE), None);
        assert_eq!(BipolarEvidence::negative(u64::MAX).checked_add(BipolarEvidence::NEGATIVE_ONE), None);
        assert_eq!(BipolarEvidence::new(u64::MAX, 0).checked_join(BipolarEvidence::positive(2)), None);
        assert_eq!(BipolarEvidence::new(1, u64::MAX).checked_join(BipolarEvidence::new(1, 1)), None);
        assert_eq!(BipolarEvidence::positive(u64::MAX).scale_by_relevance(Relevance::new(2)), None);
        assert_eq!(BipolarEvidence::positive(3).scale_by_relevance(Relevance::new(-2)), Some(BipolarEvidence::negative(6)));
        assert_eq!(BipolarEvidence::new(3, 2).scale_by_relevance(Relevance::new(-1)), Some(BipolarEvidence::new(2, 3)));
        assert_eq!(BipolarEvidence::new(3, 2).scale_by_relevance(Relevance::EMPTY), Some(BipolarEvidence::ZERO));
    }
}

//! Probabilities read from projected evidence, interpolated across
//! completion grades with the Witten-Bell rule.
//!
//! Probabilities stay exact fractions while their arithmetic fits in 128
//! bits. Past that, the interpolation continues in fixed point with 64
//! fractional bits and integer rounding, so every platform computes the same
//! values.

use super::{CompletionGrade, CompletionSupport, CompletionSupportEntries};
use crate::BipolarEvidence;
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

/// One in fixed point: fixed-point probabilities count units of 2^-64.
const FIXED_ONE: u128 = 1 << 64;
/// A graded `$` shows millionths when its exact shares would not fit in
/// 64-bit evidence counts.
const MILLION: u128 = 1_000_000;
/// Fractions with larger denominators print as decimals.
const LARGEST_PRINTED_DENOMINATOR: i128 = 1_000_000;
/// Default uniform-equivalent prior weight `M = 2.0` (`Beta(1, 1)`) propagated
/// between grades in hierarchical Beta-Witten-Bell pooling.
const BIPOLAR_HIERARCHICAL_PRIOR_WEIGHT: f64 = 2.0;

/// A probability read from an answer's evidence.
///
/// It is an exact reduced fraction while the arithmetic behind it fits in 128
/// bits. Past that it is a fixed-point value with 64 fractional bits, computed
/// with integer rounding, so every platform reads the same value. Its display
/// form is a fraction such as `9/40`, or a decimal to six places when the
/// denominator is above one million or the value is fixed point.
#[derive(Clone, Copy, Debug)]
pub struct Probability(Value);

#[derive(Clone, Copy, Debug)]
enum Value {
    // A reduced fraction with `0 <= numerator <= denominator`.
    Exact { numerator: i128, denominator: i128 },
    // The probability in units of 2^-64.
    Fixed(u128),
}

impl Probability {
    pub(super) const ZERO: Self = Self(Value::Exact { numerator: 0, denominator: 1 });

    pub(super) fn new(numerator: i128, denominator: i128) -> Option<Self> {
        if numerator < 0 || denominator <= 0 || numerator > denominator {
            return None;
        }
        let divisor = greatest_common_divisor(numerator, denominator);
        Some(Self(Value::Exact { numerator: numerator / divisor, denominator: denominator / divisor }))
    }

    fn fixed_point(value: u128) -> Self {
        Self(Value::Fixed(value))
    }

    /// Converts a unit-interval floating-point probability into a deterministic
    /// 64-bit fixed-point [`Probability`].
    pub(super) fn from_unit_f64(value: f64) -> Self {
        let clamped = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
        let scaled = (clamped * FIXED_ONE as f64).round();
        let fixed = if scaled >= FIXED_ONE as f64 { FIXED_ONE } else { scaled.max(0.0) as u128 };
        Self::fixed_point(fixed)
    }

    /// Returns the reduced numerator and denominator, or none for a
    /// fixed-point probability.
    pub fn fraction(self) -> Option<(i128, i128)> {
        match self.0 {
            Value::Exact { numerator, denominator } => Some((numerator, denominator)),
            Value::Fixed(_) => None,
        }
    }

    /// Returns whether the probability is zero.
    pub fn is_zero(self) -> bool {
        self.fixed() == 0
    }

    /// Returns the probability as a floating-point number.
    pub fn as_f64(self) -> f64 {
        match self.0 {
            Value::Exact { numerator, denominator } => numerator as f64 / denominator as f64,
            Value::Fixed(value) => value as f64 / FIXED_ONE as f64,
        }
    }

    /// Returns the probability in units of 2^-64, rounded down.
    fn fixed(self) -> u128 {
        match self.0 {
            Value::Exact { numerator, denominator } => scaled_down(numerator.unsigned_abs(), denominator.unsigned_abs()),
            Value::Fixed(value) => value,
        }
    }
}

impl Ord for Probability {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self.0, other.0) {
            (Value::Exact { numerator: a, denominator: b }, Value::Exact { numerator: c, denominator: d }) => {
                compare_fractions(a.unsigned_abs(), b.unsigned_abs(), c.unsigned_abs(), d.unsigned_abs())
            }
            _ => self.fixed().cmp(&other.fixed()),
        }
    }
}

impl PartialOrd for Probability {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Probability {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Probability {}

/// Prints a fraction such as `9/40`, or a decimal to six places when the
/// denominator is above one million or the probability is fixed point.
impl std::fmt::Display for Probability {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Value::Exact { numerator: 0, .. } => formatter.write_str("0"),
            Value::Exact { numerator, denominator: 1 } => write!(formatter, "{numerator}"),
            Value::Exact { numerator, denominator } if denominator <= LARGEST_PRINTED_DENOMINATOR => write!(formatter, "{numerator}/{denominator}"),
            _ => {
                // Round to the nearest millionth; the fixed value is at most 2^64.
                let millionths = (self.fixed() * MILLION + FIXED_ONE / 2) >> 64;
                write!(formatter, "{}.{:06}", millionths / MILLION, millionths % MILLION)
            }
        }
    }
}

/// Reads each value's probability from its graded evidence.
///
/// Every grade present forms one cumulative level that holds the positive
/// evidence of that grade and every more exact one. The most general level
/// is read as plain shares. Each more exact level then mixes its own evidence
/// with the level after it, `(c(v) + T * P_next(v)) / (c + T)`, where `c` is
/// the level's total and `T` the number of values it supports. That is
/// Witten-Bell interpolation, and an answer with one grade keeps plain shares.
/// A level without evidence, or one that adds nothing, is skipped.
///
/// The probabilities are exact fractions while every step fits in 128 bits.
/// Otherwise every value is computed in fixed point instead, rounding down at
/// each step.
pub(super) fn interpolated_probabilities<K: Ord + Clone>(support: &CompletionSupport<K>) -> Option<BTreeMap<K, Probability>> {
    let levels = cumulative_levels(support)?;
    if levels.is_empty() {
        return Some(BTreeMap::new());
    }
    let probabilities = exact_interpolation(&levels).or_else(|| fixed_interpolation(&levels))?;
    Some(probabilities.into_iter().map(|(value, probability)| (value.clone(), probability)).collect())
}

/// Reads each seen value's open-world probability together with an explicit
/// Good-Turing novelty probability (`min(1/2, n1 / N)` at the coarsest level,
/// propagated upward through every finer Witten-Bell level).
///
/// When no outcome at the coarsest level has count `1` (`n1 == 0`), the
/// novelty probability is exact `0` and every seen probability matches
/// [`interpolated_probabilities`] identically.
pub(super) fn interpolated_open_world<K: Ord + Clone>(support: &CompletionSupport<K>) -> Option<(BTreeMap<K, Probability>, Probability)> {
    let levels = cumulative_levels(support)?;
    if levels.is_empty() {
        return Some((BTreeMap::new(), Probability::ZERO));
    }
    let most_general = levels.last()?;
    let total = level_total(most_general)?;
    let n1 = i128::try_from(most_general.values().filter(|&&count| count == 1).count()).ok()?;
    if n1 == 0 {
        let probabilities = exact_interpolation(&levels).or_else(|| fixed_interpolation(&levels))?;
        return Some((probabilities.into_iter().map(|(value, probability)| (value.clone(), probability)).collect(), Probability::ZERO));
    }

    let (novel_num, novel_den, keep_num, keep_den) =
        if n1.checked_mul(2).is_some_and(|twice| twice <= total) { (n1, total, total - n1, total) } else { (1, 2, 1, 2) };
    let (probabilities, novel) = exact_open_world_interpolation(&levels, novel_num, novel_den, keep_num, keep_den)
        .or_else(|| fixed_open_world_interpolation(&levels, novel_num, novel_den, keep_num, keep_den))?;
    Some((probabilities.into_iter().map(|(value, probability)| (value.clone(), probability)).collect(), novel))
}

/// One cumulative level in explicit-scope Kneser-Ney continuation interpolation.
pub(super) enum ContinuationLevel<K> {
    /// Raw positive evidence counts (used for same-context literal matches or global backoff).
    Raw(BTreeMap<K, i128>),
    /// Per-context positive evidence maps, each normalized to total continuation weight `1`.
    Normalized(Vec<BTreeMap<K, i128>>),
}

/// Posterior Beta parameters and summary probability for one candidate outcome
/// in a bipolar answer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct BipolarPosterior {
    pub(super) evidence: BipolarEvidence,
    pub(super) finest_grade: CompletionGrade,
    pub(super) alpha: f64,
    pub(super) beta: f64,
    pub(super) probability: Probability,
}

/// Computes each candidate's Beta posterior from its exact `(pos, neg)`
/// evidence across completion grades.
///
/// Single-grade answers yield exact reduced Laplace fractions
/// `(pos + 1) / (pos + neg + 2)`. Multi-grade (`@~`) answers pool from the
/// coarsest grade to the finest via hierarchical Beta-Witten-Bell with
/// uniform-equivalent prior weight `M = 2.0`, preserving both the shrunk
/// posterior mean and effective sample size (`alpha + beta`) for Thompson
/// sampling.
pub(super) fn bipolar_posteriors<K: Ord + Clone>(support: &CompletionSupportEntries<K>) -> Option<BTreeMap<K, BipolarPosterior>> {
    let grades = support.values().flat_map(|derivations| derivations.keys().map(|(grade, _, _)| *grade)).collect::<BTreeSet<_>>();
    if grades.is_empty() {
        return Some(BTreeMap::new());
    }

    let single_grade = grades.len() == 1;
    let finest_grade = *grades.first()?;
    let num_candidates = support.len();
    // For any strictly coarser grade `g > finest_grade` when multiple outcomes
    // compete, precompute each candidate's cumulative positive count at or finer
    // than `g` so coarser fallback matches are normalized against finer/competing
    // positive evidence (Dirichlet-Beta marginal) and cannot outrank finer matches.
    let mut cumulative_pos_by_grade = BTreeMap::<CompletionGrade, u128>::new();
    let mut candidate_cum_pos = BTreeMap::<(&K, CompletionGrade), u128>::new();
    if !single_grade && num_candidates > 1 {
        for (value, derivations) in support {
            let mut running = 0_u128;
            for &grade in &grades {
                let at_grade: u128 =
                    derivations.iter().filter(|((derivation_grade, _, _), _)| *derivation_grade == grade).map(|(_, (_, ev))| u128::from(ev.pos())).sum();
                running += at_grade;
                if grade > finest_grade {
                    *cumulative_pos_by_grade.entry(grade).or_insert(0) += running;
                    candidate_cum_pos.insert((value, grade), running);
                }
            }
        }
    }

    let mut posteriors = BTreeMap::new();
    for (value, derivations) in support {
        let total_evidence = derivations.values().try_fold(BipolarEvidence::ZERO, |acc, (_, ev)| acc.checked_add(*ev))?;
        let candidate_finest_grade = derivations.keys().map(|(grade, _, _)| *grade).min().unwrap_or(finest_grade);
        let (alpha, beta, probability) = if single_grade {
            let alpha = total_evidence.pos() as f64 + 1.0;
            let beta = total_evidence.neg() as f64 + 1.0;
            let numerator = i128::from(total_evidence.pos()) + 1;
            let denominator = numerator + i128::from(total_evidence.neg()) + 1;
            (alpha, beta, Probability::new(numerator, denominator)?)
        } else {
            let mut per_grade = BTreeMap::<CompletionGrade, BipolarEvidence>::new();
            for ((grade, _, _), (_, ev)) in derivations {
                let entry = per_grade.entry(*grade).or_insert(BipolarEvidence::ZERO);
                *entry = entry.checked_add(*ev)?;
            }
            let mut mu_next = 0.5_f64;
            let mut last_alpha = 1.0_f64;
            let mut last_beta = 1.0_f64;
            for grade in grades.iter().rev() {
                let ev = per_grade.get(grade).copied().unwrap_or(BipolarEvidence::ZERO);
                let (alpha, beta) = if *grade > finest_grade && num_candidates > 1 {
                    if ev.is_empty() {
                        // This candidate had no residual rows at this coarser grade;
                        // propagate the incoming prior unmodified so finer-matched
                        // candidates are not penalized.
                        (BIPOLAR_HIERARCHICAL_PRIOR_WEIGHT * mu_next, BIPOLAR_HIERARCHICAL_PRIOR_WEIGHT * (1.0 - mu_next))
                    } else {
                        let total_cum = cumulative_pos_by_grade.get(grade).copied().unwrap_or(0);
                        let own_cum = candidate_cum_pos.get(&(value, *grade)).copied().unwrap_or(0);
                        let other_pos = total_cum.saturating_sub(own_cum);
                        (
                            ev.pos() as f64 + BIPOLAR_HIERARCHICAL_PRIOR_WEIGHT * mu_next,
                            other_pos as f64 + ev.neg() as f64 + BIPOLAR_HIERARCHICAL_PRIOR_WEIGHT * (1.0 - mu_next),
                        )
                    }
                } else {
                    (ev.pos() as f64 + BIPOLAR_HIERARCHICAL_PRIOR_WEIGHT * mu_next, ev.neg() as f64 + BIPOLAR_HIERARCHICAL_PRIOR_WEIGHT * (1.0 - mu_next))
                };
                mu_next = alpha / (alpha + beta);
                last_alpha = alpha;
                last_beta = beta;
            }
            (last_alpha, last_beta, Probability::from_unit_f64(mu_next))
        };
        posteriors.insert(value.clone(), BipolarPosterior { evidence: total_evidence, finest_grade: candidate_finest_grade, alpha, beta, probability });
    }
    Some(posteriors)
}

/// Interpolates probabilities across a hierarchy of raw same-context levels
/// and context-normalized cross-context levels using Witten-Bell backoff.
pub(super) fn interpolated_continuation<K: Ord + Clone>(levels: &[ContinuationLevel<K>]) -> Option<BTreeMap<K, Probability>> {
    if levels.is_empty() {
        return Some(BTreeMap::new());
    }
    exact_continuation_interpolation(levels).or_else(|| fixed_continuation_interpolation(levels))
}

fn cumulative_levels<K: Ord>(support: &CompletionSupport<K>) -> Option<Vec<BTreeMap<&K, i128>>> {
    let grades = support.values().flat_map(|derivations| derivations.keys().map(|(grade, _, _)| *grade)).collect::<BTreeSet<_>>();
    let mut levels: Vec<BTreeMap<&K, i128>> = Vec::new();
    for grade in grades {
        let mut level = BTreeMap::new();
        for (value, derivations) in support {
            let evidence = derivations
                .iter()
                .filter(|((derivation_grade, _, _), _)| *derivation_grade <= grade)
                .try_fold(0_i128, |evidence, (_, weight)| evidence.checked_add(i128::from(weight.count())))?;
            if evidence > 0 {
                level.insert(value, evidence);
            }
        }
        if !level.is_empty() && levels.last() != Some(&level) {
            levels.push(level);
        }
    }
    Some(levels)
}

fn exact_open_world_interpolation<'a, K: Ord>(
    levels: &[BTreeMap<&'a K, i128>],
    novel_num: i128,
    novel_den: i128,
    keep_num: i128,
    keep_den: i128,
) -> Option<(BTreeMap<&'a K, Probability>, Probability)> {
    let (most_general, specific) = levels.split_last()?;
    let total = level_total(most_general)?;
    let base_den = total.checked_mul(keep_den)?;
    let mut probabilities = most_general
        .iter()
        .map(|(value, evidence)| Some((*value, Probability::new(evidence.checked_mul(keep_num)?, base_den)?)))
        .collect::<Option<BTreeMap<_, _>>>()?;
    let mut novel = Probability::new(novel_num, novel_den)?;

    for level in specific.iter().rev() {
        let total = level_total(level)?;
        let kinds = i128::try_from(level.len()).ok()?;
        let mixed = total.checked_add(kinds)?;
        let values = probabilities.keys().chain(level.keys()).copied().collect::<BTreeSet<_>>();
        probabilities = values
            .into_iter()
            .map(|value| {
                let (next_numerator, next_denominator) = probabilities.get(value).copied().unwrap_or(Probability::ZERO).fraction()?;
                let own = level.get(value).copied().unwrap_or(0);
                let numerator = own.checked_mul(next_denominator)?.checked_add(kinds.checked_mul(next_numerator)?)?;
                Some((value, Probability::new(numerator, next_denominator.checked_mul(mixed)?)?))
            })
            .collect::<Option<_>>()?;
        let (novel_numerator, novel_denominator) = novel.fraction()?;
        novel = Probability::new(kinds.checked_mul(novel_numerator)?, novel_denominator.checked_mul(mixed)?)?;
    }
    Some((probabilities, novel))
}

fn fixed_open_world_interpolation<'a, K: Ord>(
    levels: &[BTreeMap<&'a K, i128>],
    novel_num: i128,
    novel_den: i128,
    keep_num: i128,
    keep_den: i128,
) -> Option<(BTreeMap<&'a K, Probability>, Probability)> {
    let (most_general, specific) = levels.split_last()?;
    let total = u128::try_from(level_total(most_general)?).ok()?;
    let keep_num = u128::try_from(keep_num).ok()?;
    let keep_den = u128::try_from(keep_den).ok()?;
    let base_den = total.checked_mul(keep_den)?;
    let mut probabilities = most_general
        .iter()
        .map(|(value, evidence)| Some((*value, scaled_down(u128::try_from(*evidence).ok()?.checked_mul(keep_num)?, base_den))))
        .collect::<Option<BTreeMap<_, _>>>()?;
    let mut novel = scaled_down(u128::try_from(novel_num).ok()?, u128::try_from(novel_den).ok()?);

    for level in specific.iter().rev() {
        let total = u128::try_from(level_total(level)?).ok()?;
        let kinds = u128::try_from(level.len()).ok()?;
        let mixed = total.checked_add(kinds)?;
        let values = probabilities.keys().chain(level.keys()).copied().collect::<BTreeSet<_>>();
        probabilities = values
            .into_iter()
            .map(|value| {
                let next = probabilities.get(value).copied().unwrap_or(0);
                let own = u128::try_from(level.get(value).copied().unwrap_or(0)).ok()?;
                let numerator = own.checked_mul(FIXED_ONE)?.checked_add(kinds.checked_mul(next)?)?;
                Some((value, numerator / mixed))
            })
            .collect::<Option<_>>()?;
        novel = kinds.checked_mul(novel)? / mixed;
    }
    Some((probabilities.into_iter().map(|(value, fixed)| (value, Probability::fixed_point(fixed))).collect(), Probability::fixed_point(novel)))
}

// Converts one continuation level into exact scaled integer counts `(scaled_counts, unit_scale)`
// where one effective observation (or one normalized context) equals `unit_scale`.
fn exact_scaled_continuation_level<K: Ord + Clone>(level: &ContinuationLevel<K>) -> Option<(BTreeMap<K, i128>, i128)> {
    match level {
        ContinuationLevel::Raw(counts) => {
            let filtered: BTreeMap<K, i128> = counts.iter().filter(|&(_, &c)| c > 0).map(|(k, &c)| (k.clone(), c)).collect();
            (!filtered.is_empty()).then_some((filtered, 1))
        }
        ContinuationLevel::Normalized(contexts) => {
            let mut totals = Vec::with_capacity(contexts.len());
            let mut common = 1_i128;
            for context in contexts {
                let total = context.values().filter(|&&c| c > 0).try_fold(0_i128, |acc, &c| acc.checked_add(c))?;
                if total <= 0 {
                    continue;
                }
                let divisor = greatest_common_divisor(common, total);
                common = (common / divisor).checked_mul(total)?;
                totals.push((context, total));
            }
            if totals.is_empty() {
                return None;
            }
            let mut pooled = BTreeMap::<K, i128>::new();
            for (context, total) in totals {
                let scale = common / total;
                for (value, &count) in context {
                    if count > 0 {
                        let entry = pooled.entry(value.clone()).or_insert(0);
                        *entry = entry.checked_add(count.checked_mul(scale)?)?;
                    }
                }
            }
            Some((pooled, common))
        }
    }
}

fn exact_continuation_interpolation<K: Ord + Clone>(levels: &[ContinuationLevel<K>]) -> Option<BTreeMap<K, Probability>> {
    let scaled: Vec<(BTreeMap<K, i128>, i128)> = levels.iter().map(exact_scaled_continuation_level).collect::<Option<Vec<_>>>()?;
    let ((most_general, _), specific) = scaled.split_last()?;
    let total = most_general.values().try_fold(0_i128, |acc, &v| acc.checked_add(v))?;
    if total <= 0 {
        return None;
    }
    let mut probabilities =
        most_general.iter().map(|(value, &weight)| Some((value.clone(), Probability::new(weight, total)?))).collect::<Option<BTreeMap<_, _>>>()?;

    for (level, unit_scale) in specific.iter().rev() {
        let total = level.values().try_fold(0_i128, |acc, &v| acc.checked_add(v))?;
        let kinds = i128::try_from(level.len()).ok()?.checked_mul(*unit_scale)?;
        let mixed = total.checked_add(kinds)?;
        let values = probabilities.keys().chain(level.keys()).cloned().collect::<BTreeSet<_>>();
        probabilities = values
            .into_iter()
            .map(|value| {
                let (next_numerator, next_denominator) = probabilities.get(&value).copied().unwrap_or(Probability::ZERO).fraction()?;
                let own = level.get(&value).copied().unwrap_or(0);
                let numerator = own.checked_mul(next_denominator)?.checked_add(kinds.checked_mul(next_numerator)?)?;
                Some((value, Probability::new(numerator, next_denominator.checked_mul(mixed)?)?))
            })
            .collect::<Option<_>>()?;
    }
    Some(probabilities)
}

// Fixed-point fallback (units of 2^-32 per observation/context, keeping 128-bit
// headroom when pooling many contexts with large distinct denominators).
const CONTINUATION_UNIT: u128 = 1 << 32;

fn fixed_scaled_continuation_level<K: Ord + Clone>(level: &ContinuationLevel<K>) -> Option<(BTreeMap<K, u128>, u128)> {
    match level {
        ContinuationLevel::Raw(counts) => {
            let mut pooled = BTreeMap::new();
            for (value, &count) in counts {
                if count > 0 {
                    pooled.insert(value.clone(), u128::try_from(count).ok()?.checked_mul(CONTINUATION_UNIT)?);
                }
            }
            (!pooled.is_empty()).then_some((pooled, CONTINUATION_UNIT))
        }
        ContinuationLevel::Normalized(contexts) => {
            let mut pooled = BTreeMap::<K, u128>::new();
            let mut active_contexts = 0_usize;
            for context in contexts {
                let total = context.values().filter(|&&c| c > 0).try_fold(0_u128, |acc, &c| acc.checked_add(u128::try_from(c).ok()?))?;
                if total == 0 {
                    continue;
                }
                active_contexts += 1;
                for (value, &count) in context {
                    if count > 0 {
                        let share = u128::try_from(count).ok()?.checked_mul(CONTINUATION_UNIT)? / total;
                        let entry = pooled.entry(value.clone()).or_insert(0);
                        *entry = entry.checked_add(share)?;
                    }
                }
            }
            (active_contexts > 0 && !pooled.is_empty()).then_some((pooled, CONTINUATION_UNIT))
        }
    }
}

fn fixed_continuation_interpolation<K: Ord + Clone>(levels: &[ContinuationLevel<K>]) -> Option<BTreeMap<K, Probability>> {
    let scaled: Vec<(BTreeMap<K, u128>, u128)> = levels.iter().map(fixed_scaled_continuation_level).collect::<Option<Vec<_>>>()?;
    let ((most_general, _), specific) = scaled.split_last()?;
    let total = most_general.values().try_fold(0_u128, |acc, &v| acc.checked_add(v))?;
    if total == 0 {
        return None;
    }
    let mut probabilities = most_general.iter().map(|(value, &weight)| (value.clone(), scaled_down(weight, total))).collect::<BTreeMap<_, _>>();

    for (level, unit_scale) in specific.iter().rev() {
        let total = level.values().try_fold(0_u128, |acc, &v| acc.checked_add(v))?;
        let kinds = u128::try_from(level.len()).ok()?.checked_mul(*unit_scale)?;
        let mixed = total.checked_add(kinds)?;
        let values = probabilities.keys().chain(level.keys()).cloned().collect::<BTreeSet<_>>();
        probabilities = values
            .into_iter()
            .map(|value| {
                let next = probabilities.get(&value).copied().unwrap_or(0);
                let own = level.get(&value).copied().unwrap_or(0);
                let own_fixed = scaled_down(own, mixed);
                let back_fixed = scaled_down(kinds, mixed).checked_mul(next)? >> 64;
                Some((value, own_fixed.saturating_add(back_fixed).min(FIXED_ONE)))
            })
            .collect::<Option<_>>()?;
    }
    Some(probabilities.into_iter().map(|(value, fixed)| (value, Probability::fixed_point(fixed))).collect())
}

fn exact_interpolation<'a, K: Ord>(levels: &[BTreeMap<&'a K, i128>]) -> Option<BTreeMap<&'a K, Probability>> {
    let (most_general, specific) = levels.split_last()?;
    let total = level_total(most_general)?;
    let mut probabilities =
        most_general.iter().map(|(value, evidence)| Some((*value, Probability::new(*evidence, total)?))).collect::<Option<BTreeMap<_, _>>>()?;
    for level in specific.iter().rev() {
        let total = level_total(level)?;
        let kinds = i128::try_from(level.len()).ok()?;
        let mixed = total.checked_add(kinds)?;
        let values = probabilities.keys().chain(level.keys()).copied().collect::<BTreeSet<_>>();
        probabilities = values
            .into_iter()
            .map(|value| {
                let (next_numerator, next_denominator) = probabilities.get(value).copied().unwrap_or(Probability::ZERO).fraction()?;
                let own = level.get(value).copied().unwrap_or(0);
                let numerator = own.checked_mul(next_denominator)?.checked_add(kinds.checked_mul(next_numerator)?)?;
                Some((value, Probability::new(numerator, next_denominator.checked_mul(mixed)?)?))
            })
            .collect::<Option<_>>()?;
    }
    Some(probabilities)
}

fn fixed_interpolation<'a, K: Ord>(levels: &[BTreeMap<&'a K, i128>]) -> Option<BTreeMap<&'a K, Probability>> {
    let (most_general, specific) = levels.split_last()?;
    let total = u128::try_from(level_total(most_general)?).ok()?;
    let mut probabilities =
        most_general.iter().map(|(value, evidence)| Some((*value, scaled_down(u128::try_from(*evidence).ok()?, total)))).collect::<Option<BTreeMap<_, _>>>()?;
    for level in specific.iter().rev() {
        let total = u128::try_from(level_total(level)?).ok()?;
        let kinds = u128::try_from(level.len()).ok()?;
        let mixed = total.checked_add(kinds)?;
        let values = probabilities.keys().chain(level.keys()).copied().collect::<BTreeSet<_>>();
        probabilities = values
            .into_iter()
            .map(|value| {
                let next = probabilities.get(value).copied().unwrap_or(0);
                let own = u128::try_from(level.get(value).copied().unwrap_or(0)).ok()?;
                let numerator = own.checked_mul(FIXED_ONE)?.checked_add(kinds.checked_mul(next)?)?;
                Some((value, numerator / mixed))
            })
            .collect::<Option<_>>()?;
    }
    Some(probabilities.into_iter().map(|(value, fixed)| (value, Probability::fixed_point(fixed))).collect())
}

/// Adds the probabilities in each group, as a projection adds the complete
/// rows that give each of its values. The sums stay exact fractions while
/// every one fits in 128 bits. Otherwise every sum is taken in fixed point
/// from values rounded down, as the interpolation rounds.
pub(super) fn summed_probabilities<K: Ord + Clone>(groups: &BTreeMap<K, Vec<Probability>>) -> Option<BTreeMap<K, Probability>> {
    let exact = groups.iter().map(|(key, probabilities)| Some((key.clone(), exact_sum(probabilities)?))).collect::<Option<BTreeMap<_, _>>>();
    if exact.is_some() {
        return exact;
    }
    groups
        .iter()
        .map(|(key, probabilities)| {
            let fixed = probabilities.iter().try_fold(0_u128, |total, probability| total.checked_add(probability.fixed()))?;
            Some((key.clone(), Probability::fixed_point(fixed.min(FIXED_ONE))))
        })
        .collect()
}

// Adds exact fractions over their least common denominator, or returns none
// for a fixed-point value or a sum that would not fit in 128 bits.
fn exact_sum(probabilities: &[Probability]) -> Option<Probability> {
    let (numerator, denominator) = probabilities.iter().try_fold((0_i128, 1_i128), |(numerator, denominator), probability| {
        let (other_numerator, other_denominator) = probability.fraction()?;
        let common = (denominator / greatest_common_divisor(denominator, other_denominator)).checked_mul(other_denominator)?;
        let total = numerator.checked_mul(common / denominator)?.checked_add(other_numerator.checked_mul(common / other_denominator)?)?;
        let divisor = greatest_common_divisor(total, common);
        Some((total / divisor, common / divisor))
    })?;
    Probability::new(numerator, denominator)
}

/// Restates the probabilities as whole-number shares to draw from: exact
/// shares over their common denominator when those fit in 128 bits,
/// otherwise each probability in units of 2^-64.
pub(super) fn draw_shares<K: Ord + Clone>(probabilities: &BTreeMap<K, Probability>) -> BTreeMap<K, u128> {
    if let Some(shares) = exact_shares(probabilities) {
        return shares.into_iter().map(|(value, share)| (value, share.unsigned_abs())).collect();
    }
    probabilities.iter().map(|(value, probability)| (value.clone(), probability.fixed())).collect()
}

/// Restates the probabilities as the whole-number shares a graded `$` shows:
/// exact shares over their common denominator when each fits in 64 bits,
/// otherwise millionths, rounded so that they add to one million.
pub(super) fn displayed_shares<K: Ord + Clone>(probabilities: &BTreeMap<K, Probability>) -> BTreeMap<K, i64> {
    let exact = exact_shares(probabilities)
        .and_then(|shares| shares.into_iter().map(|(value, share)| Some((value, i64::try_from(share).ok()?))).collect::<Option<BTreeMap<_, _>>>());
    if let Some(shares) = exact {
        return shares;
    }

    // Round every probability down to millionths, then give the units still
    // missing from one million to the largest remainders, earlier values
    // first among equal remainders.
    let mut shares = probabilities
        .iter()
        .map(|(value, probability)| {
            let scaled = probability.fixed() * MILLION;
            (value.clone(), scaled >> 64, scaled & (FIXED_ONE - 1))
        })
        .collect::<Vec<_>>();
    let missing = MILLION.saturating_sub(shares.iter().map(|(_, share, _)| share).sum());
    let mut order = (0..shares.len()).collect::<Vec<_>>();
    order.sort_by(|left, right| shares[*right].2.cmp(&shares[*left].2).then(left.cmp(right)));
    for index in order.into_iter().take(usize::try_from(missing).unwrap_or(usize::MAX)) {
        shares[index].1 += 1;
    }
    shares.into_iter().map(|(value, share, _)| (value, i64::try_from(share).unwrap_or(i64::MAX))).collect()
}

/// Returns exact whole-number shares over the probabilities' common
/// denominator, or none when a probability is fixed point or a share would
/// not fit in 128 bits.
fn exact_shares<K: Ord + Clone>(probabilities: &BTreeMap<K, Probability>) -> Option<BTreeMap<K, i128>> {
    let fractions = probabilities.iter().map(|(value, probability)| Some((value, probability.fraction()?))).collect::<Option<Vec<_>>>()?;
    let common = fractions.iter().try_fold(1_i128, |common, (_, (_, denominator))| {
        let divisor = greatest_common_divisor(common, *denominator);
        (common / divisor).checked_mul(*denominator)
    })?;
    fractions.into_iter().map(|(value, (numerator, denominator))| Some((value.clone(), numerator.checked_mul(common / denominator)?))).collect()
}

/// Returns `numerator / denominator` in units of 2^-64, rounded down, for
/// `numerator <= denominator`. Binary long division keeps every step within
/// 128 bits.
fn scaled_down(numerator: u128, denominator: u128) -> u128 {
    if numerator >= denominator {
        return FIXED_ONE;
    }
    let (mut remainder, mut quotient) = (numerator, 0_u128);
    for _ in 0..64 {
        // The remainder stays below a denominator of at most 2^127, so
        // doubling it cannot overflow.
        remainder <<= 1;
        quotient <<= 1;
        if remainder >= denominator {
            remainder -= denominator;
            quotient |= 1;
        }
    }
    quotient
}

/// Compares `a / b` with `c / d` exactly by comparing their continued
/// fraction terms, so no product can overflow.
fn compare_fractions(mut a: u128, mut b: u128, mut c: u128, mut d: u128) -> Ordering {
    let mut reversed = false;
    loop {
        let order = match (a / b).cmp(&(c / d)) {
            Ordering::Equal => match (a % b, c % d) {
                (0, 0) => Ordering::Equal,
                (0, _) => Ordering::Less,
                (_, 0) => Ordering::Greater,
                (left, right) => {
                    // Equal whole parts: compare the remaining fractions by
                    // their reciprocals, which reverses the order.
                    (a, b, c, d) = (b, left, d, right);
                    reversed = !reversed;
                    continue;
                }
            },
            order => order,
        };
        return if reversed { order.reverse() } else { order };
    }
}

fn level_total<K>(level: &BTreeMap<&K, i128>) -> Option<i128> {
    level.values().try_fold(0_i128, |total, evidence| total.checked_add(*evidence))
}

fn greatest_common_divisor(mut left: i128, mut right: i128) -> i128 {
    while right != 0 {
        (left, right) = (right, left % right);
    }
    left
}

#[cfg(test)]
mod tests {
    use super::super::{CompletionGrade, CompletionProjectionSupport, Pangine, QuestionSource};
    use super::*;
    use crate::Relevance;

    #[test]
    fn probabilities_reduce_and_compare_exactly() {
        assert_eq!(Probability::new(2, 4).unwrap().fraction(), Some((1, 2)));
        assert_eq!(Probability::new(0, 7).unwrap().fraction(), Some((0, 1)));
        assert!(Probability::new(-1, 2).is_none());
        assert!(Probability::new(1, 0).is_none());
        assert!(Probability::new(3, 2).is_none());
        assert!(Probability::new(1, 3).unwrap() < Probability::new(1, 2).unwrap());
        assert_eq!(Probability::new(9, 40).unwrap().cmp(&Probability::new(18, 80).unwrap()), Ordering::Equal);

        // Fractions whose cross products overflow 128 bits still compare exactly.
        let close = Probability::new(i128::MAX - 2, i128::MAX - 1).unwrap();
        let closer = Probability::new(i128::MAX - 1, i128::MAX).unwrap();
        assert!(close < closer);
        assert_eq!(closer.cmp(&closer), Ordering::Equal);
    }

    #[test]
    fn shares_are_exact_while_they_fit_and_millionths_after() {
        let small = BTreeMap::from([("C-D", Probability::new(9, 40).unwrap()), ("E-D", Probability::new(23, 120).unwrap())]);
        assert_eq!(displayed_shares(&small), BTreeMap::from([("C-D", 27), ("E-D", 23)]));
        assert_eq!(draw_shares(&small), BTreeMap::from([("C-D", 27), ("E-D", 23)]));

        // Two thirds and one third over a denominator past 64 bits: the
        // displayed shares round to millionths and still add to one million.
        let wide = (1_i128 << 70) * 3;
        let large = BTreeMap::from([("a", Probability::new(1 << 71, wide).unwrap()), ("b", Probability::new((1 << 70) + 1, wide).unwrap())]);
        assert_eq!(displayed_shares(&large), BTreeMap::from([("a", 666_667), ("b", 333_333)]));
    }

    #[test]
    fn interpolation_moves_to_fixed_point_past_128_bits() {
        // An exact case and cases at distances 1 to 22 with prime counts: the
        // exact answer would need a 137-bit denominator.
        let mut pangine = Pangine::new();
        let counts = [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43, 47, 53, 59, 61, 67, 71, 73, 2, 3];
        let mut support = CompletionProjectionSupport::new();
        for (level, count) in counts.into_iter().enumerate() {
            let value = pangine.reference_name(&format!("b{level}"));
            let grade = if level == 0 { CompletionGrade::Exact } else { CompletionGrade::Generalized { distance: level } };
            let source = QuestionSource::from_subject(value.clone());
            support.insert(value, BTreeMap::from([((grade, Relevance::DEFAULT, BTreeSet::from([source])), Relevance::new(count))]));
        }

        let probabilities = interpolated_probabilities(&support).expect("fixed-point probabilities");
        let named = |name: &str| probabilities.iter().find(|(value, _)| pangine.get_name(value) == Some(name)).map(|(_, probability)| *probability).unwrap();
        assert!(probabilities.values().all(|probability| probability.fraction().is_none()));
        let total = probabilities.values().map(|probability| probability.fixed()).sum::<u128>();
        assert!(FIXED_ONE - total < 32, "rounding down loses only a few units of 2^-64");

        // The exact values, computed separately with arbitrary precision.
        for (name, expected) in [("b0", 0.778_933_339_697_455), ("b1", 0.168_400_009_546_183), ("b2", 0.042_571_444_481_734), ("b9", 0.000_000_015_010_673)] {
            assert!((named(name).as_f64() - expected).abs() < 1e-15, "{name}");
        }
        assert!(named("b0") > named("b1") && named("b1") > named("b2"));
        assert_eq!(named("b0").to_string(), "0.778933");
        assert_eq!(draw_shares(&probabilities).values().sum::<u128>(), total);
        assert_eq!(displayed_shares(&probabilities).values().sum::<i64>(), 1_000_000);
    }

    #[test]
    fn probabilities_print_as_fractions_or_decimals() {
        assert_eq!(Probability::new(0, 1).unwrap().to_string(), "0");
        assert_eq!(Probability::new(1, 1).unwrap().to_string(), "1");
        assert_eq!(Probability::new(9, 40).unwrap().to_string(), "9/40");
        assert_eq!(Probability::new(1, 1_000_000).unwrap().to_string(), "1/1000000");
        assert_eq!(Probability::new(2, 3_000_001).unwrap().to_string(), "0.000001");
        assert_eq!(Probability::new(108_340_675_114_792_281_569, 156_302_554_713_764_659_200).unwrap().to_string(), "0.693147");
        assert_eq!(Probability::fixed_point(FIXED_ONE / 4).to_string(), "0.250000");
    }

    #[test]
    fn open_world_interpolation_preserves_exact_unit_sum_and_zero_when_no_singletons() {
        let mut pangine = Pangine::new();
        let a = pangine.reference_name("a");
        let b = pangine.reference_name("b");
        let c = pangine.reference_name("c");

        // All counts >= 2 -> novelty is exact 0.
        let closed = CompletionProjectionSupport::from([
            (
                a.clone(),
                BTreeMap::from([((CompletionGrade::Exact, Relevance::DEFAULT, BTreeSet::from([QuestionSource::from_subject(a.clone())])), Relevance::new(3))]),
            ),
            (
                b.clone(),
                BTreeMap::from([((CompletionGrade::Exact, Relevance::DEFAULT, BTreeSet::from([QuestionSource::from_subject(b.clone())])), Relevance::new(2))]),
            ),
        ]);
        let (seen, novel) = interpolated_open_world(&closed).unwrap();
        assert_eq!(novel.fraction(), Some((0, 1)));
        assert_eq!(seen[&a].fraction(), Some((3, 5)));
        assert_eq!(seen[&b].fraction(), Some((2, 5)));

        // Coarsest level has a=3, b=1, c=1 (N=5, n1=2 -> p_novel_base=2/5) and exact level has a=3.
        let open = CompletionProjectionSupport::from([
            (
                a.clone(),
                BTreeMap::from([((CompletionGrade::Exact, Relevance::DEFAULT, BTreeSet::from([QuestionSource::from_subject(a.clone())])), Relevance::new(3))]),
            ),
            (
                b.clone(),
                BTreeMap::from([(
                    (CompletionGrade::Generalized { distance: 1 }, Relevance::DEFAULT, BTreeSet::from([QuestionSource::from_subject(b.clone())])),
                    Relevance::new(1),
                )]),
            ),
            (
                c.clone(),
                BTreeMap::from([(
                    (CompletionGrade::Generalized { distance: 1 }, Relevance::DEFAULT, BTreeSet::from([QuestionSource::from_subject(c.clone())])),
                    Relevance::new(1),
                )]),
            ),
        ]);
        let (seen, novel) = interpolated_open_world(&open).unwrap();
        // Base: a=9/25, b=3/25, c=3/25, novel=2/5=10/25. Exact level (c=3, T=1, mixed=4):
        // P(a) = (3 + 9/25)/4 = 84/100 = 21/25; P(b)=3/100; P(c)=3/100; P(novel)=2/20=1/10=10/100.
        assert_eq!(seen[&a].fraction(), Some((21, 25)));
        assert_eq!(seen[&b].fraction(), Some((3, 100)));
        assert_eq!(seen[&c].fraction(), Some((3, 100)));
        assert_eq!(novel.fraction(), Some((1, 10)));
    }

    #[test]
    fn continuation_interpolation_normalizes_contexts_exactly_and_with_fixed_point_fallback() {
        let levels = vec![
            ContinuationLevel::Raw(BTreeMap::from([("lose", 19), ("win", 1)])),
            ContinuationLevel::Normalized(vec![BTreeMap::from([("win", 4), ("lose", 1)]), BTreeMap::from([("win", 1), ("lose", 19)])]),
        ];
        let probs = interpolated_continuation(&levels).unwrap();
        assert_eq!(probs["lose"].fraction(), Some((403, 440)));
        assert_eq!(probs["win"].fraction(), Some((37, 440)));

        // Many prime denominators force fixed-point fallback while staying calibrated.
        let primes = [2, 3, 5, 7, 11, 13, 17, 19, 23, 29, 31, 37, 41, 43, 47, 53, 59, 61, 67, 71, 73, 79, 83, 89, 97, 101];
        let contexts: Vec<BTreeMap<&str, i128>> = primes.into_iter().map(|p| BTreeMap::from([("yes", p - 1), ("no", 1)])).collect();
        let fixed_probs = interpolated_continuation(&[ContinuationLevel::Normalized(contexts)]).unwrap();
        assert!(fixed_probs["yes"].fraction().is_none());
        assert!(fixed_probs["yes"].as_f64() > 0.90 && fixed_probs["no"].as_f64() < 0.10);
    }
}

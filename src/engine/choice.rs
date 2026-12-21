//! Choice (`^`): the most probable value wins, and canonical order breaks ties. For an exact answer or a plain value, that is the greatest positive evidence count.
//!
//! Sampled choice (`^~`) draws a value with probability equal to its share instead, from a seeded generator that each engine owns.

use super::{
    interpolation::{draw_shares, BipolarPosterior, Probability},
    ConceptId, ConceptKind, LiveConceptAnswer, Pangine,
};
use std::cmp::Ordering;
use std::collections::BTreeMap;

/// The seed of a new engine's generator, so the same commands draw the same
/// values in every run.
const DEFAULT_SAMPLE_SEED: u64 = 0;

/// How `^`, `^~`, and conservative choice pick one value.
#[derive(Clone, Copy)]
pub(super) enum Choice {
    /// `^`: the most probable value (Beta posterior mean on bipolar answers),
    /// with canonical order breaking ties.
    MostProbable,
    /// `^~`: a value drawn by probability share (positive-only) or
    /// deterministic seeded Thompson sampling from `Beta(alpha, beta)` (bipolar).
    Sampled,
    /// Conservative choice maximizing Wilson lower confidence bound at `z`.
    Conservative(f64),
}

/// The generator that `^~` draws from: splitmix64, whose 64 bits of state and
/// integer arithmetic give the same sequence on every platform.
pub(super) struct SampleGenerator {
    state: u64,
}

impl Default for SampleGenerator {
    fn default() -> Self {
        Self { state: DEFAULT_SAMPLE_SEED }
    }
}

impl SampleGenerator {
    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    /// Returns an integer drawn uniformly from `0..bound`, or none when
    /// `bound` is zero.
    fn below(&mut self, bound: u128) -> Option<u128> {
        if bound == 0 {
            return None;
        }

        // Discarding the highest partial run of 128-bit draws leaves every
        // value below `bound` equally likely.
        let discarded = bound.wrapping_neg() % bound;
        loop {
            let high = u128::from(self.next_u64());
            let low = u128::from(self.next_u64());
            let draw = (high << 64) | low;
            if draw <= u128::MAX - discarded {
                return Some(draw % bound);
            }
        }
    }

    /// Returns a deterministic uniform float in `[0, 1)` using 53 bits of precision.
    fn unit_f64(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) / ((1_u64 << 53) as f64)
    }

    /// Returns a deterministic uniform float bounded strictly inside `(0, 1)`.
    fn open_unit_f64(&mut self) -> f64 {
        self.unit_f64().clamp(1e-15, 1.0 - 1e-15)
    }

    /// Standard normal draw via Box-Muller transform.
    fn next_normal(&mut self) -> f64 {
        let u1 = self.open_unit_f64();
        let u2 = self.unit_f64();
        (-2.0 * u1.ln()).sqrt() * (std::f64::consts::TAU * u2).cos()
    }

    /// Marsaglia-Tsang sampler for `Gamma(shape, 1.0)` with Johnk/Ahrens-Dieter
    /// boost for `0 < shape < 1`.
    fn next_gamma(&mut self, shape: f64) -> f64 {
        let k = shape.max(1e-6);
        if k < 1.0 {
            let u = self.open_unit_f64();
            return self.next_gamma(k + 1.0) * u.powf(1.0 / k);
        }
        let d = k - 1.0 / 3.0;
        let c = 1.0 / (9.0 * d).sqrt();
        loop {
            let x = self.next_normal();
            let v_root = 1.0 + c * x;
            if v_root <= 0.0 {
                continue;
            }
            let v = v_root * v_root * v_root;
            let u = self.open_unit_f64();
            if u < 1.0 - 0.0331 * x * x * x * x {
                return d * v;
            }
            if u.ln() < 0.5 * x * x + d * (1.0 - v + v.ln()) {
                return d * v;
            }
        }
    }

    /// Exact deterministic `Beta(alpha, beta)` sample for Thompson sampling `^~`.
    pub(super) fn next_beta(&mut self, alpha: f64, beta: f64) -> f64 {
        let x = self.next_gamma(alpha);
        let y = self.next_gamma(beta);
        let sum = x + y;
        if sum <= 0.0 || !sum.is_finite() {
            0.5
        } else {
            (x / sum).clamp(0.0, 1.0)
        }
    }
}

impl Pangine {
    /// Seeds the generator that `^~` and
    /// [`AnswerView::sample`](crate::AnswerView::sample) draw from.
    ///
    /// A new engine starts from seed 0, so the same commands draw the same
    /// values in every run. Each draw advances the generator.
    pub fn set_sample_seed(&mut self, seed: u64) {
        self.sampler = SampleGenerator { state: seed };
    }

    pub(super) fn make_decision(&mut self, concept: &ConceptId, choice: Choice) -> Option<ConceptId> {
        if !self.owns(concept) {
            return None;
        }
        if self.shared_live_answer(concept).is_some() {
            return self.choose_from_live_answer(concept, choice);
        }

        let concept = self.get_value(concept)?;
        if !matches!(concept.0.kind, ConceptKind::Unordered) {
            return Some(concept);
        }

        let members = concept.0.subconcepts.iter();
        match choice {
            Choice::MostProbable | Choice::Conservative(_) => {
                self.select_greatest_positive(members.map(|(candidate, relevance)| (candidate, relevance.count())))
            }
            Choice::Sampled => {
                self.draw_weighted(members.filter_map(|(candidate, relevance)| Some((candidate.clone(), u128::try_from(relevance.count()).ok()?))))
            }
        }
    }

    fn select_greatest_positive<'a>(&self, candidates: impl IntoIterator<Item = (&'a ConceptId, i64)>) -> Option<ConceptId> {
        let mut selected = None;
        for (candidate, count) in candidates {
            if count <= 0 {
                continue;
            }

            let canonical = self.format_concept(candidate, false);
            let replace = match &selected {
                None => true,
                Some((greatest, earliest, _)) => count > *greatest || (count == *greatest && canonical < *earliest),
            };
            if replace {
                selected = Some((count, canonical, candidate));
            }
        }
        selected.map(|(_, _, candidate)| candidate.clone())
    }

    fn choose_from_live_answer(&mut self, template: &ConceptId, choice: Choice) -> Option<ConceptId> {
        let (_, live) = self.shared_live_answer(template)?;
        let (selected, answer) = live.answer.choose(self, template, choice)?;
        let next = LiveConceptAnswer::successor(self, live.revision, answer)?;
        self.install_live_answer(next)?;
        Some(selected)
    }

    // A linked answer's values are chosen by the probabilities it reads: plain
    // shares of the positive counts for an exact answer, or the probabilities
    // a graded one reads from its complete rows.
    pub(super) fn select_projection_candidate(&mut self, probabilities: BTreeMap<ConceptId, Probability>, choice: Choice) -> Option<ConceptId> {
        match choice {
            Choice::MostProbable | Choice::Conservative(_) => self.select_most_probable(probabilities),
            Choice::Sampled => self.draw_weighted(draw_shares(&probabilities)),
        }
    }

    // Selects one candidate from bipolar Beta posteriors:
    // - `MostProbable`: highest Beta posterior mean, then highest total strength,
    //   then earliest canonical spelling.
    // - `Conservative(z)`: highest Wilson lower confidence bound at `z`, then
    //   highest Beta posterior mean, then highest total strength, then canonical spelling.
    // - `Sampled`: deterministic seeded Thompson sampling from `Beta(alpha, beta)`
    //   evaluated in canonical spelling order so partition routing never changes draws.
    pub(super) fn select_bipolar_candidate(&mut self, posteriors: BTreeMap<ConceptId, BipolarPosterior>, choice: Choice) -> Option<ConceptId> {
        let mut candidates =
            posteriors.into_iter().map(|(candidate, posterior)| (self.format_concept(&candidate, false), candidate, posterior)).collect::<Vec<_>>();
        candidates.sort_by(|(left, ..), (right, ..)| left.cmp(right));

        match choice {
            Choice::MostProbable => candidates
                .into_iter()
                .max_by(|(left_name, _, left), (right_name, _, right)| {
                    left.probability
                        .cmp(&right.probability)
                        .then_with(|| left.evidence.strength().cmp(&right.evidence.strength()))
                        .then_with(|| right_name.cmp(left_name))
                })
                .map(|(_, candidate, _)| candidate),
            Choice::Conservative(z) => candidates
                .into_iter()
                .max_by(|(left_name, _, left), (right_name, _, right)| {
                    let left_not_demoted = left.evidence.status() != crate::EpistemicStatus::Demoted;
                    let right_not_demoted = right.evidence.status() != crate::EpistemicStatus::Demoted;
                    let left_lcb = left.evidence.wilson_lcb(z);
                    let right_lcb = right.evidence.wilson_lcb(z);
                    left_not_demoted
                        .cmp(&right_not_demoted)
                        .then_with(|| right.finest_grade.cmp(&left.finest_grade))
                        .then_with(|| left_lcb.total_cmp(&right_lcb))
                        .then_with(|| left.probability.cmp(&right.probability))
                        .then_with(|| left.evidence.strength().cmp(&right.evidence.strength()))
                        .then_with(|| right_name.cmp(left_name))
                })
                .map(|(_, candidate, _)| candidate),
            Choice::Sampled => {
                let mut best: Option<(f64, String, ConceptId)> = None;
                for (name, candidate, posterior) in candidates {
                    let draw = self.sampler.next_beta(posterior.alpha, posterior.beta);
                    let replace = match &best {
                        None => true,
                        Some((best_draw, best_name, _)) => match draw.total_cmp(best_draw) {
                            Ordering::Greater => true,
                            Ordering::Equal => name < *best_name,
                            Ordering::Less => false,
                        },
                    };
                    if replace {
                        best = Some((draw, name, candidate));
                    }
                }
                best.map(|(_, _, candidate)| candidate)
            }
        }
    }

    fn select_most_probable(&self, probabilities: BTreeMap<ConceptId, Probability>) -> Option<ConceptId> {
        let mut selected = None;
        for (candidate, probability) in probabilities {
            if probability.is_zero() {
                continue;
            }

            let canonical = self.format_concept(&candidate, false);
            let replace = match &selected {
                None => true,
                Some((greatest, earliest, _)) => probability > *greatest || (probability == *greatest && canonical < *earliest),
            };
            if replace {
                selected = Some((probability, canonical, candidate));
            }
        }
        selected.map(|(_, _, candidate)| candidate)
    }

    // Draws one candidate with probability proportional to its weight. The
    // candidates line up in canonical spelling order, so a draw depends only
    // on the weights and the generator, never on the order in which an engine
    // allocated its Concepts.
    fn draw_weighted(&mut self, weights: impl IntoIterator<Item = (ConceptId, u128)>) -> Option<ConceptId> {
        let mut candidates = weights
            .into_iter()
            .filter(|(_, weight)| *weight > 0)
            .map(|(candidate, weight)| (self.format_concept(&candidate, false), weight, candidate))
            .collect::<Vec<_>>();
        candidates.sort_by(|(left, ..), (right, ..)| left.cmp(right));

        let total = candidates.iter().try_fold(0_u128, |total, (_, weight, _)| total.checked_add(*weight))?;
        let mut draw = self.sampler.below(total)?;
        for (_, weight, candidate) in candidates {
            if draw < weight {
                return Some(candidate);
            }
            draw -= weight;
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_generator_is_splitmix64() {
        // The first outputs of the reference splitmix64 seeded with 0.
        let mut generator = SampleGenerator::default();
        let outputs = [generator.next_u64(), generator.next_u64(), generator.next_u64()];
        assert_eq!(outputs, [0xe220_a839_7b1d_cdaf, 0x6e78_9e6a_a1b9_65f4, 0x06c4_5d18_8009_454f]);
    }

    #[test]
    fn draws_cover_every_value_below_the_bound_and_none_beyond_it() {
        let mut generator = SampleGenerator { state: 7 };
        assert_eq!(generator.below(0), None);
        assert_eq!(generator.below(1), Some(0));

        let mut seen = [0_usize; 6];
        for _ in 0..6_000 {
            let draw = generator.below(6).expect("a positive bound");
            seen[usize::try_from(draw).expect("a small draw")] += 1;
        }
        assert!(seen.iter().all(|count| (900..=1_100).contains(count)), "uneven draws: {seen:?}");

        let near_the_top = u128::MAX / 3 * 2;
        assert!((0..100).all(|_| generator.below(near_the_top).is_some_and(|draw| draw < near_the_top)));
    }

    #[test]
    fn beta_sampler_is_deterministic_and_matches_posterior_means() {
        let mut first = SampleGenerator { state: 42 };
        let mut second = SampleGenerator { state: 42 };
        for (alpha, beta, expected_mean) in [(1.0, 1.0, 0.5), (10.0, 2.0, 10.0 / 12.0), (0.5, 0.5, 0.5), (2.0, 8.0, 0.2)] {
            let mut sum = 0.0;
            for _ in 0..4_000 {
                let a = first.next_beta(alpha, beta);
                let b = second.next_beta(alpha, beta);
                assert_eq!(a.to_bits(), b.to_bits());
                assert!((0.0..=1.0).contains(&a));
                sum += a;
            }
            let mean = sum / 4_000.0;
            assert!((mean - expected_mean).abs() < 0.025, "Beta({alpha}, {beta}) mean {mean} vs {expected_mean}");
        }
    }
}

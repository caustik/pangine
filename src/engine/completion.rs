use super::concept_answer::PartialAnswer;
use super::interpolation::{
    bipolar_posteriors, displayed_shares, interpolated_continuation, interpolated_open_world, interpolated_probabilities, summed_probabilities,
    BipolarPosterior, ContinuationLevel, Probability,
};
use super::{
    choice::Choice, CompletionProjectionSupport, CompletionProjectionSupportEntries, CompletionSupport, CompletionSupportEntries, ConceptId, ConceptKind,
    ConceptMap, DerivationKey, Pangine, ProjectionAssignment, QuestionSelector, QuestionSource, QuestionSourceView,
};
use crate::{BipolarEvidence, Relevance};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Identifies one proper contiguous ordered window projected from a complete
/// ordered source Concept.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct CompletionOrderedWindow {
    pub(super) parent: ConceptId,
    pub(super) parent_occurrence: Vec<CompletionOrderedStep>,
    pub(super) start: usize,
    pub(super) width: usize,
}

impl CompletionOrderedWindow {
    /// Returns the complete ordered Concept containing the projected window.
    #[cfg(test)]
    pub(super) fn parent(&self) -> &ConceptId {
        &self.parent
    }

    /// Returns the number of ordered components in the window.
    #[cfg(test)]
    pub(super) fn width(&self) -> usize {
        self.width
    }
}

/// Identifies one ordered-component descent on the way to a projected window.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct CompletionOrderedStep {
    pub(super) parent: ConceptId,
    pub(super) position: usize,
}

impl CompletionOrderedStep {
    /// Returns the ordered Concept containing this component occurrence.
    #[cfg(test)]
    pub(super) fn parent(&self) -> &ConceptId {
        &self.parent
    }

    /// Returns the zero-based component position selected from `parent`.
    #[cfg(test)]
    pub(super) fn position(&self) -> usize {
        self.position
    }
}

/// Identifies the represented source occurrence that supplied one Percept
/// binding along a route.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct CompletionBindingOrigin {
    pub(super) parent: ConceptId,
    pub(super) parent_occurrence: Vec<CompletionOrderedStep>,
    pub(super) span_start: usize,
    pub(super) span_width: usize,
    pub(super) nested_path: Vec<usize>,
}

impl CompletionBindingOrigin {
    /// Returns the complete ordered Concept containing the bound occurrence.
    #[cfg(test)]
    pub(super) fn parent(&self) -> &ConceptId {
        &self.parent
    }

    /// Iterates over the ordered component steps locating `parent` inside the
    /// complete source Concept.
    #[cfg(test)]
    pub(super) fn parent_occurrence(&self) -> impl Iterator<Item = &CompletionOrderedStep> {
        self.parent_occurrence.iter()
    }

    /// Returns the zero-based start of the bound span inside `parent`.
    #[cfg(test)]
    pub(super) fn span_start(&self) -> usize {
        self.span_start
    }

    /// Returns the width of the bound span inside `parent`.
    #[cfg(test)]
    pub(super) fn span_width(&self) -> usize {
        self.span_width
    }
}

/// One correlated route by which a source view can participate in a
/// completion.
///
/// Selected entries and binding origins constrain same-source joins.
/// Coefficient ancestors and ordered-window descriptions remain annotations;
/// none is interpreted as a count, score, or new Concept identity.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct CompletionRoute {
    pub(super) coefficient_ancestors: BTreeSet<ConceptId>,
    pub(super) selected_entries: BTreeMap<ConceptId, ConceptId>,
    pub(super) ordered_windows: BTreeSet<CompletionOrderedWindow>,
    pub(super) binding_origins: BTreeMap<ConceptId, BTreeSet<CompletionBindingOrigin>>,
}

impl CompletionRoute {
    /// Iterates over `(container, selected entry)` commitments on this route.
    #[cfg(test)]
    pub(super) fn selected_entries(&self) -> impl Iterator<Item = (&ConceptId, &ConceptId)> {
        self.selected_entries.iter()
    }

    /// Iterates over proper ordered windows projected along this route.
    #[cfg(test)]
    pub(super) fn ordered_windows(&self) -> impl Iterator<Item = &CompletionOrderedWindow> {
        self.ordered_windows.iter()
    }

    /// Iterates over the source occurrences associated with each constrained
    /// Percept binding on this route.
    ///
    /// A missing Percept has no occurrence constraint. Several origins for one
    /// Percept are alternatives; same-source route joins retain their
    /// intersection.
    #[cfg(test)]
    pub(super) fn binding_origins(&self) -> impl Iterator<Item = (&ConceptId, &BTreeSet<CompletionBindingOrigin>)> {
        self.binding_origins.iter()
    }
}

/// Identifies which side of a structural match supplied an unmatched remainder.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum CompletionRemainderSide {
    /// The selected source contained structure not consumed by the question.
    Source,
    /// The question contained context not supplied by the selected source.
    Question,
}

/// Retains unmatched structure rather than silently treating it as irrelevant.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CompletionRemainder {
    pub(super) side: CompletionRemainderSide,
    pub(super) ordered_path: Vec<usize>,
    pub(super) concept: ConceptId,
}

impl CompletionRemainder {
    /// Returns the side that supplied the unmatched structure.
    pub fn side(&self) -> CompletionRemainderSide {
        self.side
    }

    /// Returns the ordered-component path containing the unmatched structure.
    pub fn ordered_path(&self) -> &[usize] {
        &self.ordered_path
    }

    /// Returns the unmatched structure.
    pub fn concept(&self) -> &ConceptId {
        &self.concept
    }
}

#[derive(Clone, Default)]
struct StructuralCompletion {
    assignment: ProjectionAssignment,
    binding_paths: BTreeMap<ConceptId, BTreeSet<Vec<usize>>>,
    remainders: BTreeSet<CompletionRemainder>,
}

impl PartialEq for StructuralCompletion {
    fn eq(&self, other: &Self) -> bool {
        self.assignment == other.assignment && self.remainders == other.remainders
    }
}

impl Eq for StructuralCompletion {}

impl PartialOrd for StructuralCompletion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for StructuralCompletion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.assignment.cmp(&other.assignment).then_with(|| self.remainders.cmp(&other.remainders))
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct CompletionEvidenceSource {
    clause: ConceptId,
    source_view: QuestionSourceView,
    source_route_products: BTreeSet<CompletionRoute>,
    assignment: ProjectionAssignment,
    remainders: BTreeSet<CompletionRemainder>,
}

/// Describes one selected source fragment participating in a completion.
///
/// Immutable source matching details are shared across derived answers, and
/// answer adjustment imports complete fragments without changing them.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct CompletionEvidence {
    source: Rc<CompletionEvidenceSource>,
}

pub(super) struct CompletionEvidenceParts {
    pub(super) source: QuestionSource,
    pub(super) clause: ConceptId,
    pub(super) matched: ConceptId,
    pub(super) routes: BTreeSet<CompletionRoute>,
    pub(super) source_route_products: BTreeSet<CompletionRoute>,
    pub(super) assignment: ProjectionAssignment,
    pub(super) remainders: BTreeSet<CompletionRemainder>,
}

impl CompletionEvidence {
    pub(super) fn from_parts(parts: CompletionEvidenceParts) -> Self {
        let source_view = QuestionSourceView { source: parts.source, matched: parts.matched, routes: parts.routes };
        let source = CompletionEvidenceSource {
            clause: parts.clause,
            source_view,
            source_route_products: parts.source_route_products,
            assignment: parts.assignment,
            remainders: parts.remainders,
        };
        Self { source: Rc::new(source) }
    }

    /// Returns the question clause matched by this evidence.
    pub fn clause(&self) -> &ConceptId {
        &self.source.clause
    }

    /// Returns the selected Percept owning the source Concept, when a retained
    /// Percept supplied this evidence.
    pub fn source_percept(&self) -> Option<&ConceptId> {
        self.source.source_view.source.percept()
    }

    /// Returns the source subject supplying this evidence.
    ///
    /// For retained experience this is the individual selected Percept that
    /// owns the Concept. For a direct question it is the complete ordinary
    /// Concept supplied on the left.
    pub fn source_subject(&self) -> &ConceptId {
        self.source.source_view.source.subject()
    }

    /// Returns the complete source Concept supplying this evidence.
    ///
    /// A retained Percept supplies one of its direct subconcepts. A direct
    /// ordinary Concept supplies itself.
    pub fn source_concept(&self) -> &ConceptId {
        &self.source.source_view.source.concept
    }

    /// Returns the evidence count of the source Concept.
    ///
    /// Direct ordinary Concepts have default relevance.
    pub fn source_relevance(&self) -> Relevance {
        self.source.source_view.source.relevance
    }

    /// Returns the exact `(pos, neg)` bipolar evidence of the source Concept.
    ///
    /// Direct ordinary Concepts carry [`BipolarEvidence::ONE`].
    pub fn source_evidence(&self) -> BipolarEvidence {
        self.source.source_view.source.evidence
    }

    /// Returns the recursive source view matched by the clause.
    pub fn matched(&self) -> &ConceptId {
        &self.source.source_view.matched
    }

    /// Iterates over the alternative correlated routes to this matched source
    /// view before it joins the other clauses in the completion.
    pub(super) fn routes(&self) -> impl Iterator<Item = &CompletionRoute> {
        self.source.source_view.routes.iter()
    }

    /// Iterates over the surviving route constraints for this complete source
    /// participation after all same-source clauses have joined.
    ///
    /// Every evidence fragment from the same source in one completion exposes
    /// the same set. These compact products retain selected entries and the
    /// binding origins shared across clauses. Full coefficient and window
    /// annotations remain on each fragment's [`Self::routes`] and can be kept
    /// factorized by fragment identity rather than expanded as a Cartesian
    /// product during recognition.
    pub(super) fn source_route_products(&self) -> impl Iterator<Item = &CompletionRoute> {
        self.source.source_route_products.iter()
    }

    pub(super) fn with_source_route_products(&self, source_route_products: BTreeSet<CompletionRoute>) -> Self {
        let mut updated = self.clone();
        Rc::make_mut(&mut updated.source).source_route_products = source_route_products;
        updated
    }

    /// Iterates over the alternative coefficient-ancestor routes that reached
    /// this canonical matched source view.
    ///
    /// Each inner set contains ordinary Concepts such as `x2(F)` crossed along
    /// one route. Different inner sets are alternatives, not simultaneous
    /// factors. A route for an exact wrapper match is empty because it crosses
    /// no coefficient boundary.
    #[cfg(test)]
    pub(super) fn coefficient_ancestor_routes(&self) -> impl Iterator<Item = &BTreeSet<ConceptId>> {
        self.source.source_view.routes.iter().map(|route| &route.coefficient_ancestors)
    }

    /// Iterates over coefficient-bearing ancestors across every alternative
    /// route to this matched view.
    ///
    /// An ancestor shared by several routes can occur more than once. Use
    /// [`Self::coefficient_ancestor_routes`] when the distinction between
    /// alternatives matters. Equal ancestors under distinct source owners are
    /// distinguishable only when paired with this evidence's source fields.
    /// Nothing interprets a coefficient as occurrences, support, or a score.
    #[cfg(test)]
    pub(super) fn coefficient_ancestors(&self) -> impl Iterator<Item = &ConceptId> {
        self.source.source_view.routes.iter().flat_map(|route| route.coefficient_ancestors.iter())
    }

    /// Iterates over complete source entries selected while reaching this view.
    ///
    /// Each pair is `(containing Concept, selected entry)`. Evidence fragments
    /// from the same source can join only when they select the same entry for a
    /// shared container. Direct grouped unordered entries are selected
    /// immediately. A complete ordered entry is selected when one of its proper
    /// windows participates, and a coefficient around either entry preserves
    /// that boundary. Flat relation atoms, including atoms that merely contain
    /// a nested group, add no selection. This flattened compatibility view can
    /// repeat or discard correlations across alternative routes; use
    /// [`Self::routes`] for exact route-local selections. Both values are
    /// ordinary Concepts, so this is derived provenance rather than a new
    /// stored value type.
    #[cfg(test)]
    pub(super) fn selected_entries(&self) -> impl Iterator<Item = (&ConceptId, &ConceptId)> {
        self.source.source_view.routes.iter().flat_map(|route| route.selected_entries.iter())
    }

    /// Returns the value assigned to `percept` by this evidence fragment.
    pub fn binding(&self, percept: &ConceptId) -> Option<&ConceptId> {
        self.source.assignment.get(percept)
    }

    pub(super) fn bindings(&self) -> impl Iterator<Item = (&ConceptId, &ConceptId)> {
        self.source.assignment.iter()
    }

    /// Returns unmatched structure retained by this evidence fragment.
    pub fn remainders(&self) -> impl Iterator<Item = &CompletionRemainder> {
        self.source.remainders.iter()
    }

    fn question_source(&self) -> &QuestionSource {
        &self.source.source_view.source
    }
}

/// One question-to-case name correspondence found during generalized matching.
///
/// Only differing pairs (`question != case_value`) are recorded. When a
/// repeated question name splits across multiple case values, each distinct
/// pair appears.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct CompletionAlignment {
    question: ConceptId,
    case_value: ConceptId,
}

impl CompletionAlignment {
    pub(super) fn new(question: ConceptId, case_value: ConceptId) -> Self {
        Self { question, case_value }
    }

    /// Returns the question name that was aligned.
    pub fn question(&self) -> &ConceptId {
        &self.question
    }

    /// Returns the remembered-case value that matched it.
    pub fn case_value(&self) -> &ConceptId {
        &self.case_value
    }
}

/// Evidence imported into a completion by answer adjustment.
///
/// It keeps one complete derivation of a matching row from another answer,
/// the grade that derivation was proven at, any generalized name alignments,
/// and the signed factor that the adjustment applied to it.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct CompletionAdjustment {
    pub(super) grade: CompletionGrade,
    pub(super) factor: Relevance,
    pub(super) evidence: Vec<CompletionEvidence>,
    pub(super) alignments: Vec<CompletionAlignment>,
    pub(super) schema: Option<ConceptId>,
}

/// How closely a completion answers the question as asked.
///
/// Grades are ordered from the most exact to the most general, and a graded
/// answer interpolates its probabilities down that order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CompletionGrade {
    /// One experience proves the question, or experiences are joined through
    /// a blank the question shares. This is every completion `@` returns.
    Exact,
    /// Clause groups that share no blank were proven by separate experiences,
    /// which only a graded question allows.
    Composed,
    /// A consolidated Level-1 Concept schema (literal relations, entity
    /// variables or BIC-verified concrete entities) matches the question with
    /// an intact relational skeleton.
    SchemaL1 {
        /// Number of binary entity-entity relational edges in the query left unmatched.
        unmatched_rels: usize,
        /// Number of matched binary entity-entity relational edges.
        matched_rels: usize,
        /// Number of schema premise clauses left unmatched (unary attributes).
        unmatched_clauses: usize,
        /// Total number of schema premise clauses matched.
        matched_clauses: usize,
        /// Number of distinct concrete experiences supporting this schema.
        support: usize,
    },
    /// One remembered experience matches the question's shape while some of
    /// its names or entities differ. The distance counts each vocabulary name
    /// occurrence that differs from the question, plus one for each extra
    /// value that a repeated vocabulary name takes.
    Generalized {
        /// How far the experience is from the question as asked.
        distance: usize,
    },
    /// One remembered experience partially matches an anchored multi-clause
    /// entity question via connected maximum common subgraph under 1-to-1
    /// entity bijection and literal vocabulary match.
    ConcretePartial {
        /// Binary relational clauses in the query left unmatched.
        unmatched_rels: usize,
        /// Total premise clauses in the query left unmatched.
        unmatched_clauses: usize,
    },
    /// A consolidated Level-2 Concept schema (entity variables and relation
    /// variables) matches the question with an intact relational skeleton.
    SchemaL2 {
        /// Number of binary entity-entity relational edges in the query left unmatched.
        unmatched_rels: usize,
        /// Number of matched binary entity-entity relational edges.
        matched_rels: usize,
        /// Number of schema premise clauses left unmatched (unary attributes).
        unmatched_clauses: usize,
        /// Total number of schema premise clauses matched.
        matched_clauses: usize,
        /// Number of distinct concrete experiences supporting this schema.
        support: usize,
    },
    /// Coarsest memory backoff supplying the base empirical distribution over
    /// outcomes for Witten-Bell interpolation.
    GlobalBackoff,
}

impl CompletionGrade {
    fn sort_key(self) -> (u8, usize, usize, u8, std::cmp::Reverse<usize>, std::cmp::Reverse<usize>, usize) {
        use std::cmp::Reverse;
        match self {
            Self::Exact => (0, 0, 0, 0, Reverse(0), Reverse(0), 0),
            Self::Composed => (1, 0, 0, 0, Reverse(0), Reverse(0), 0),
            // Anchored structural grades compete on one common specificity scale:
            // fewer unmatched query edges first, then fewer unmatched clauses,
            // then sub-tier preference (SchemaL1 < Generalized(0) < ConcretePartial < SchemaL2).
            Self::SchemaL1 { unmatched_rels, matched_rels, unmatched_clauses, matched_clauses, support } => {
                (2, unmatched_rels, unmatched_clauses, 0, Reverse(matched_rels), Reverse(matched_clauses), support)
            }
            Self::Generalized { distance: 0 } => (2, 0, 0, 1, Reverse(0), Reverse(0), 0),
            Self::ConcretePartial { unmatched_rels, unmatched_clauses } => (2, unmatched_rels, unmatched_clauses, 2, Reverse(0), Reverse(0), 0),
            Self::SchemaL2 { unmatched_rels, matched_rels, unmatched_clauses, matched_clauses, support } => {
                (2, unmatched_rels, unmatched_clauses, 3, Reverse(matched_rels), Reverse(matched_clauses), support)
            }
            Self::Generalized { distance } => (3, distance, 0, 0, Reverse(0), Reverse(0), 0),
            Self::GlobalBackoff => (4, 0, 0, 0, Reverse(0), Reverse(0), 0),
        }
    }

    /// Returns the grade of a row joined from rows of these two grades.
    pub(super) fn joined(self, other: Self) -> Self {
        match (self, other) {
            (Self::Generalized { distance: left }, Self::Generalized { distance: right }) => Self::Generalized { distance: left.saturating_add(right) },
            (
                Self::ConcretePartial { unmatched_rels: left_rels, unmatched_clauses: left_clauses },
                Self::ConcretePartial { unmatched_rels: right_rels, unmatched_clauses: right_clauses },
            ) => Self::ConcretePartial { unmatched_rels: left_rels.saturating_add(right_rels), unmatched_clauses: left_clauses.saturating_add(right_clauses) },
            _ => self.max(other),
        }
    }
}

impl Ord for CompletionGrade {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.sort_key().cmp(&other.sort_key())
    }
}

impl PartialOrd for CompletionGrade {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

/// One proof-bearing correlated grounding of every Percept hole in a question.
/// Distinct clause-to-source proofs can therefore produce distinct completions
/// with the same grounded assignment. Answer adjustment can add signed
/// derivations imported from matching rows of another answer.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Completion {
    assignment: ProjectionAssignment,
    evidence: Vec<CompletionEvidence>,
    adjustments: Vec<CompletionAdjustment>,
    grade: CompletionGrade,
    alignments: Vec<CompletionAlignment>,
    schema: Option<ConceptId>,
}

impl Completion {
    pub(super) fn from_parts(
        assignment: ProjectionAssignment,
        evidence: Vec<CompletionEvidence>,
        adjustments: Vec<CompletionAdjustment>,
        grade: CompletionGrade,
        mut alignments: Vec<CompletionAlignment>,
    ) -> Self {
        alignments.sort();
        alignments.dedup();
        Self { assignment, evidence, adjustments, grade, alignments, schema: None }
    }

    pub(super) fn with_schema(mut self, schema: Option<ConceptId>) -> Self {
        self.schema = schema;
        self
    }

    /// Returns the value assigned to `percept` in this completion.
    pub fn binding(&self, percept: &ConceptId) -> Option<&ConceptId> {
        self.assignment.get(percept)
    }

    /// Iterates over the complete correlated assignment.
    pub fn bindings(&self) -> impl Iterator<Item = (&ConceptId, &ConceptId)> {
        self.assignment.iter()
    }

    /// Returns the source fragments that prove this completion's own question.
    ///
    /// Evidence imported by answer adjustment is kept apart from this proof;
    /// [`AnswerPossibility::support`](crate::AnswerPossibility::support)
    /// reports both.
    pub fn evidence(&self) -> &[CompletionEvidence] {
        &self.evidence
    }

    /// Returns how closely this completion answers the question as asked.
    pub fn grade(&self) -> CompletionGrade {
        self.grade
    }

    /// Returns the differing question-to-case name correspondences found when
    /// this completion was generalized, or an empty slice for exact and
    /// composed rows.
    pub fn alignments(&self) -> &[CompletionAlignment] {
        &self.alignments
    }

    /// Returns the consolidated schema Concept that produced this completion,
    /// when it matched via a Level-1 or Level-2 schema.
    pub fn schema(&self) -> Option<&ConceptId> {
        self.schema.as_ref()
    }

    /// Returns the derivations imported by answer adjustment.
    pub(super) fn adjustments(&self) -> &[CompletionAdjustment] {
        &self.adjustments
    }

    /// Iterates over this completion's derivations with their grades: its own
    /// proof at the row's grade with the default factor, then every imported
    /// adjustment at the grade it was proven at with its signed factor.
    pub(super) fn derivations(&self) -> impl Iterator<Item = (CompletionGrade, Relevance, &[CompletionEvidence], &[CompletionAlignment], Option<&ConceptId>)> {
        std::iter::once((self.grade, Relevance::DEFAULT, self.evidence.as_slice(), self.alignments.as_slice(), self.schema.as_ref())).chain(
            self.adjustments.iter().map(|adjustment| {
                (adjustment.grade, adjustment.factor, adjustment.evidence.as_slice(), adjustment.alignments.as_slice(), adjustment.schema.as_ref())
            }),
        )
    }

    /// Returns whether the row and every derivation imported into it are exact.
    pub(super) fn is_exact(&self) -> bool {
        self.grade == CompletionGrade::Exact && self.adjustments.iter().all(|adjustment| adjustment.grade == CompletionGrade::Exact)
    }

    /// Returns whether any source behind this row carries refuting (`neg > 0`) evidence.
    pub(super) fn has_negative_source(&self) -> bool {
        self.derivations().any(|(_, _, evidence, _, _)| evidence.iter().any(|fragment| fragment.source_evidence().has_negative()))
    }
}

/// A structural question and all of its proof-bearing correlated groundings.
#[derive(Clone)]
pub struct CompletionResult {
    question: ConceptId,
    pub(super) completions: Vec<Completion>,
    skipped_generalizations: Vec<ConceptId>,
}

impl CompletionResult {
    pub(super) fn from_parts(question: ConceptId, completions: Vec<Completion>) -> Self {
        Self { question, completions, skipped_generalizations: Vec::new() }
    }

    /// Returns the structural question supplied to the evaluator.
    pub fn question(&self) -> &ConceptId {
        &self.question
    }

    /// Returns every proof-bearing correlated grounding in canonical order.
    pub fn completions(&self) -> &[Completion] {
        &self.completions
    }

    /// Returns whether any source across this result carries refuting (`neg > 0`)
    /// evidence, activating bipolar Beta/Thompson semantics.
    pub fn is_bipolar(&self) -> bool {
        self.completions.iter().any(Completion::has_negative_source)
    }

    /// Returns whether any remembered experience exceeded the per-experience
    /// alignment search step budget during generalized matching.
    pub fn generalization_budget_exceeded(&self) -> bool {
        !self.skipped_generalizations.is_empty()
    }

    /// Returns the remembered experience Concepts whose generalized alignment
    /// search exceeded the per-experience step budget and were skipped.
    pub fn skipped_generalizations(&self) -> &[ConceptId] {
        &self.skipped_generalizations
    }

    fn add_completions(&mut self, completions: Vec<Completion>) {
        self.completions.extend(completions);
        self.completions.sort();
        self.completions.dedup();
    }
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Injection {
    completion: StructuralCompletion,
    used_candidates: BTreeSet<usize>,
}

impl Pangine {
    /// Completes a structural question exactly, as `@` does.
    ///
    /// The selector may be one Percept, an unordered default-relevance set of
    /// distinct Percepts, or one structural subject Concept. Selected Percepts
    /// supply their remembered Concepts; a structural subject is one complete
    /// source with default relevance, and Percepts embedded in it remain
    /// represented references. The read-only global Percept supplies its
    /// computed view of live ordinary Concepts through the same Percept path;
    /// selector meaning never depends on a Percept's value shape.
    ///
    /// Top-level unordered collections of ordered clauses form one conjunction.
    /// Repeated Percept holes are shared variables, and each returned completion
    /// retains a correlated assignment, source evidence, and unmatched context.
    /// Clauses without a shared Percept remain connected through complete
    /// source experiences instead of freely crossing source records.
    pub fn complete(&mut self, selector: &ConceptId, question: &ConceptId) -> Option<CompletionResult> {
        self.complete_selector(selector, question, false)
    }

    /// Completes a structural question as `@~` does: the exact completions,
    /// composed completions whose clause groups that share no blank were
    /// proven by separate experiences, and generalized completions from single
    /// experiences that match the question's shape with some names changed.
    ///
    /// Every completion reports its [`CompletionGrade`], and a graded answer
    /// interpolates its probabilities from the exact grade toward the more
    /// general ones.
    pub fn complete_graded(&mut self, selector: &ConceptId, question: &ConceptId) -> Option<CompletionResult> {
        self.complete_selector(selector, question, true)
    }

    fn complete_selector(&mut self, selector: &ConceptId, question: &ConceptId, graded: bool) -> Option<CompletionResult> {
        if !self.owns(selector) {
            return None;
        }
        let selector = self.question_selector(selector);
        self.complete_selected_question(selector, question, graded)
    }

    pub(super) fn complete_selected_question(&mut self, selector: QuestionSelector, question: &ConceptId, graded: bool) -> Option<CompletionResult> {
        match selector {
            QuestionSelector::Percepts(percepts) => self.complete_percepts(&percepts, question, graded),
            QuestionSelector::Subject(subject) => self.complete_structural_subject(&subject, question, graded),
        }
    }

    /// Completes a structural question exactly against Concepts retained by
    /// Percepts.
    #[cfg(test)]
    pub(super) fn complete_question(&mut self, sources: &[ConceptId], question: &ConceptId) -> Option<CompletionResult> {
        self.complete_percepts(sources, question, false)
    }

    /// Completes a structural question exactly against one ordinary Concept.
    #[cfg(test)]
    pub(super) fn complete_subject(&mut self, subject: &ConceptId, question: &ConceptId) -> Option<CompletionResult> {
        self.complete_structural_subject(subject, question, false)
    }

    // A question over memories held by partition engines maps to them.
    // Otherwise this engine answers as the only partition: it maps the
    // question over its own experience and reduces that one partial answer.
    fn complete_percepts(&mut self, sources: &[ConceptId], question: &ConceptId, graded: bool) -> Option<CompletionResult> {
        if graded && sources.iter().any(|source| self.percept_schemas.contains_key(&source.index()) || self.percept_hierarchical.contains_key(&source.index()))
        {
            return self.complete_percepts_with_schemas(sources, question);
        }
        if self.selects_partitioned_memory(sources) {
            return self.complete_partitioned(sources, question, graded);
        }
        let part = self.partial_answer(sources, question, graded)?;
        self.reduce_partial_answers(question, [part], graded)
    }

    // When any queried memory has consolidated schemas or an opt-in
    // hierarchical motif index, compute exact/composed matches first, run
    // hierarchical motif matching for any chunked memory, apply flat schema
    // matching (`M6`) for remaining consolidated memories, and run concrete
    // `M4`/`M3` fallback for any uncovered memory—keeping each concrete
    // experience at its single finest grade across schemas and M4.
    fn complete_percepts_with_schemas(&mut self, sources: &[ConceptId], question: &ConceptId) -> Option<CompletionResult> {
        if !self.valid_question_sources(sources, question) {
            return None;
        }
        let mut result = if self.selects_partitioned_memory(sources) {
            self.complete_partitioned_exact_and_composed(sources, question)?
        } else {
            let part = self.partial_answer(sources, question, false)?;
            self.reduce_partial_answers(question, [part], true)?
        };

        let exact_sources: BTreeSet<QuestionSource> = result
            .completions
            .iter()
            .filter(|completion| completion.grade == CompletionGrade::Exact)
            .flat_map(|completion| completion.evidence.iter().map(|fragment| fragment.question_source().clone()))
            .collect();

        let (hier_rows, hier_covered) = self.hierarchical_completions(sources, question, &exact_sources).unwrap_or_default();
        let remaining_sources: Vec<ConceptId> = sources.iter().filter(|source| !hier_covered.contains(*source)).cloned().collect();

        let (schema_rows, schema_covered) = if remaining_sources.is_empty() {
            (Vec::new(), BTreeSet::new())
        } else {
            self.schema_completions(&remaining_sources, question, &exact_sources).unwrap_or_default()
        };
        let uncovered: Vec<ConceptId> = remaining_sources.into_iter().filter(|source| !schema_covered.contains(source)).collect();
        let mut fallback_gen = Vec::new();
        if !uncovered.is_empty() {
            let fallback = if self.selects_partitioned_memory(&uncovered) {
                self.complete_partitioned(&uncovered, question, true)?
            } else {
                let part = self.partial_answer(&uncovered, question, true)?;
                self.reduce_partial_answers(question, [part], true)?
            };
            fallback_gen
                .extend(fallback.completions.into_iter().filter(|completion| !matches!(completion.grade, CompletionGrade::Exact | CompletionGrade::Composed)));
            result.skipped_generalizations.extend(fallback.skipped_generalizations);
            result.skipped_generalizations.sort();
            result.skipped_generalizations.dedup();
        }
        if !hier_rows.is_empty() {
            result.add_completions(hier_rows);
        }
        if schema_rows.is_empty() {
            result.add_completions(fallback_gen);
        } else if fallback_gen.is_empty() {
            result.add_completions(schema_rows);
        } else {
            result.add_completions(merge_finest_completions_by_source(schema_rows, fallback_gen, &exact_sources));
        }
        Some(result)
    }

    // The complete subject is treated as one source Concept with default
    // relevance. It is not split into synthetic experiences, and the returned
    // evidence therefore has no source Percept.
    fn complete_structural_subject(&mut self, subject: &ConceptId, question: &ConceptId, graded: bool) -> Option<CompletionResult> {
        if !self.owns(subject) || !self.owns(question) {
            return None;
        }

        let concrete = vec![QuestionSource::from_subject(subject.clone())];
        let part = self.partial_answer_over(question, graded, &concrete, |pangine, question| pangine.subject_question_snapshot(subject, question))?;
        self.reduce_partial_answers(question, [part], graded)
    }

    /// Answers a question over the experience that these Percepts hold in this
    /// engine, as one partition's share for a reducer: every clause's
    /// evidence, and for a graded question the generalized rows.
    pub(super) fn partial_answer(&mut self, sources: &[ConceptId], question: &ConceptId, graded: bool) -> Option<PartialAnswer> {
        if !self.valid_question_sources(sources, question) {
            return None;
        }

        let concrete = if graded { self.collect_concrete_sources(sources) } else { Vec::new() };
        self.partial_answer_over(question, graded, &concrete, |pangine, question| pangine.question_snapshot(sources, question))
    }

    fn collect_concrete_sources(&self, sources: &[ConceptId]) -> Vec<QuestionSource> {
        let mut concrete = Vec::new();
        for percept in sources {
            if let Some(entries) = self.question_source_entries(percept) {
                for (concept, (relevance, evidence)) in entries {
                    concrete.push(QuestionSource::from_percept_with_evidence(percept.clone(), concept, relevance, evidence));
                }
            }
        }
        concrete
    }

    // A question selects one or more distinct Percepts of this engine.
    pub(super) fn valid_question_sources(&self, sources: &[ConceptId], question: &ConceptId) -> bool {
        !sources.is_empty()
            && self.owns(question)
            && sources.iter().all(|source| self.is_percept(source))
            && sources.iter().collect::<BTreeSet<_>>().len() == sources.len()
    }

    // Each source view is matched on its own, so the evidence for experience
    // divided among partitions is the union of each partition's evidence. A
    // generalized row comes from one experience, which lives in one partition.
    fn partial_answer_over(
        &mut self,
        question: &ConceptId,
        graded: bool,
        concrete_sources: &[QuestionSource],
        snapshot: impl Fn(&mut Self, &ConceptId) -> super::QuestionSnapshot,
    ) -> Option<PartialAnswer> {
        let clauses = question_clauses(question);
        let shared_percepts = self.shared_clause_percepts(&clauses);
        let question_snapshot = snapshot(self, question);
        let mut evidence = BTreeSet::new();
        for clause in &clauses {
            evidence.extend(self.clause_evidence(clause, &question_snapshot, &shared_percepts));
        }
        let (generalized, skipped_generalizations) = if graded {
            if let Some(query) = self.extract_anchored_query(question) {
                let rows = self.partial_entity_completions(&query, question, concrete_sources);
                (rows.into_iter().collect(), BTreeSet::new())
            } else {
                let result = self.generalized_completions(question, snapshot)?;
                (result.completions.into_iter().collect(), result.skipped_sources)
            }
        } else {
            (BTreeSet::new(), BTreeSet::new())
        };
        Some(PartialAnswer { evidence, generalized, skipped_generalizations })
    }

    /// Reduces partial answers from every partition to the result that one
    /// engine holding all of their experience gives: the merged evidence joins
    /// clause by clause, the joined rows are graded, and the generalized rows
    /// are added.
    pub(super) fn reduce_partial_answers(
        &self,
        question: &ConceptId,
        parts: impl IntoIterator<Item = PartialAnswer>,
        graded: bool,
    ) -> Option<CompletionResult> {
        if !self.owns(question) {
            return None;
        }

        let merged = parts.into_iter().fold(PartialAnswer::default(), PartialAnswer::merge);
        let allow_composed = graded && self.extract_anchored_query(question).is_none();
        let products =
            join_question_clauses(question, |clause| merged.evidence.iter().filter(|fragment| fragment.clause() == clause).cloned().collect(), allow_composed);
        let mut result = self.graded_result(question, products, graded);
        if graded {
            result.add_completions(merged.generalized.into_iter().collect());
            result.skipped_generalizations = merged.skipped_generalizations.into_iter().collect();
        }
        Some(result)
    }

    /// Completes a question over one snapshot of source views, matching each
    /// clause only while rows remain.
    #[cfg(test)]
    pub(super) fn complete_question_snapshot(&mut self, question: &ConceptId, snapshot: &super::QuestionSnapshot, graded: bool) -> CompletionResult {
        let clauses = question_clauses(question);
        let shared_percepts = self.shared_clause_percepts(&clauses);
        let allow_composed = graded && self.extract_anchored_query(question).is_none();
        let products = join_question_clauses(question, |clause| self.clause_evidence(clause, snapshot, &shared_percepts), allow_composed);
        self.graded_result(question, products, graded)
    }

    // Matches one clause against every source view in a snapshot.
    pub(super) fn clause_evidence(
        &mut self,
        clause: &ConceptId,
        snapshot: &super::QuestionSnapshot,
        shared_percepts: &BTreeSet<ConceptId>,
    ) -> BTreeSet<CompletionEvidence> {
        let mut clause_evidence = BTreeSet::new();
        for ((source, matched, _), routes) in snapshot {
            for completion in self.source_view_completions(matched, clause) {
                let routes = routes_with_binding_origins(routes, &completion.binding_paths);
                let source_route_products = source_route_constraints(&routes, shared_percepts);
                clause_evidence.insert(CompletionEvidence {
                    source: Rc::new(CompletionEvidenceSource {
                        clause: clause.clone(),
                        source_route_products,
                        source_view: QuestionSourceView { source: source.clone(), matched: matched.clone(), routes },
                        assignment: completion.assignment,
                        remainders: completion.remainders,
                    }),
                });
            }
        }
        clause_evidence
    }

    // Keeps the joined rows that bind every output. A row whose unconnected
    // clause groups come from separate experiences is not exact. A graded
    // question keeps it as a composed row.
    fn graded_result(&self, question: &ConceptId, products: BTreeSet<Completion>, graded: bool) -> CompletionResult {
        let clause_groups = question_clause_groups(question);
        let clause_group_count = clause_groups.len();
        let group_by_clause = clause_groups
            .into_iter()
            .enumerate()
            .flat_map(|(group, clauses)| clauses.into_iter().map(move |clause| (clause, group)))
            .collect::<BTreeMap<_, _>>();
        let mut outputs = BTreeSet::new();
        self.collect_output_percepts(question, &mut outputs);
        let completions = products
            .into_iter()
            .filter(|completion| outputs.iter().all(|output| completion.assignment.contains_key(output)))
            .filter_map(|mut completion| {
                if completion_sources_connect_clause_groups(&completion, &group_by_clause, clause_group_count) {
                    Some(completion)
                } else {
                    completion.grade = CompletionGrade::Composed;
                    graded.then_some(completion)
                }
            })
            .collect();
        CompletionResult { question: question.clone(), completions, skipped_generalizations: Vec::new() }
    }

    /// Joins compatible rows of two answers.
    ///
    /// A joined row is weighed as the product of its two rows, so every pair
    /// of their derivations becomes one derivation of the joined row. A source
    /// on both sides still counts once within each joined derivation. A joined
    /// row or derivation takes the less exact grade of its two parts, and two
    /// generalized parts add their distances.
    pub(super) fn join_completion_results(
        &self,
        left: &CompletionResult,
        left_outputs: &BTreeSet<ConceptId>,
        right: &CompletionResult,
        right_outputs: &BTreeSet<ConceptId>,
        question: &ConceptId,
    ) -> Option<CompletionResult> {
        let active_outputs = left_outputs.union(right_outputs).cloned().collect::<BTreeSet<_>>();
        let mut completions = BTreeSet::new();
        for left_completion in &left.completions {
            for right_completion in &right.completions {
                let left_assignment = active_completion_assignment(left_completion, left_outputs);
                let right_assignment = active_completion_assignment(right_completion, right_outputs);
                let Some(assignment) = Self::merge_projection_assignments(&left_assignment, &right_assignment) else {
                    continue;
                };
                let Some(evidence) = joined_evidence(&left_completion.evidence, &right_completion.evidence, &active_outputs) else {
                    continue;
                };
                let mut adjustments = BTreeSet::new();
                for (left_index, (left_grade, left_factor, left_evidence, left_alignments, left_schema)) in left_completion.derivations().enumerate() {
                    for (right_index, (right_grade, right_factor, right_evidence, right_alignments, right_schema)) in right_completion.derivations().enumerate()
                    {
                        if left_index == 0 && right_index == 0 {
                            continue;
                        }
                        let Some(evidence) = joined_evidence(left_evidence, right_evidence, &active_outputs) else {
                            continue;
                        };
                        let grade = left_grade.joined(right_grade);
                        let alignments = merged_alignments(left_alignments, right_alignments);
                        let schema = left_schema.or(right_schema).cloned();
                        adjustments.insert(CompletionAdjustment { grade, factor: left_factor.checked_mul(right_factor)?, evidence, alignments, schema });
                    }
                }
                let grade = left_completion.grade.joined(right_completion.grade);
                let alignments = merged_alignments(&left_completion.alignments, &right_completion.alignments);
                let schema = left_completion.schema.clone().or_else(|| right_completion.schema.clone());
                completions.insert(Completion { assignment, evidence, adjustments: adjustments.into_iter().collect(), grade, alignments, schema });
            }
        }
        Some(CompletionResult { question: question.clone(), completions: completions.into_iter().collect(), skipped_generalizations: Vec::new() })
    }

    /// Imports every derivation of each matching adjustment row into the
    /// target rows, multiplied by `factor`.
    ///
    /// Each imported derivation keeps the grade it was proven at, so evidence
    /// from a graded answer enters the target below its exact evidence. A
    /// target with composed or generalized rows cannot be adjusted, because
    /// each of one value's rows would take the same evidence. Importing a
    /// derivation that a target row already holds with the same factor changes
    /// nothing, so repeating an adjustment is idempotent.
    pub(super) fn adjust_completion_result(
        &mut self,
        target: &CompletionResult,
        target_template: &ConceptId,
        adjustment: &CompletionResult,
        adjustment_template: &ConceptId,
        factor: Relevance,
    ) -> Option<CompletionResult> {
        if target.completions.iter().any(|completion| completion.grade != CompletionGrade::Exact) {
            return None;
        }
        if factor.is_empty() {
            return Some(target.clone());
        }

        let adjustment_candidates = adjustment
            .completions
            .iter()
            .map(|completion| self.instantiate_completion_inner(adjustment_template, &completion.assignment).map(|candidate| (candidate, completion)))
            .collect::<Option<Vec<_>>>()?;
        let mut completions = BTreeSet::new();

        for target_completion in &target.completions {
            let target_candidate = self.instantiate_completion_inner(target_template, &target_completion.assignment)?;
            let mut adjusted = target_completion.clone();

            for (_, adjustment_completion) in adjustment_candidates.iter().filter(|(candidate, _)| *candidate == target_candidate) {
                for (grade, derivation_factor, evidence, alignments, schema) in adjustment_completion.derivations() {
                    adjusted.adjustments.push(CompletionAdjustment {
                        grade,
                        factor: factor.checked_mul(derivation_factor)?,
                        evidence: evidence.to_vec(),
                        alignments: alignments.to_vec(),
                        schema: schema.cloned(),
                    });
                }
            }

            adjusted.adjustments.sort();
            adjusted.adjustments.dedup();
            completions.insert(adjusted);
        }

        Some(CompletionResult { question: target.question.clone(), completions: completions.into_iter().collect(), skipped_generalizations: Vec::new() })
    }

    pub(super) fn shared_clause_percepts(&self, clauses: &[ConceptId]) -> BTreeSet<ConceptId> {
        let mut counts = BTreeMap::new();
        for clause in clauses {
            let mut percepts = BTreeSet::new();
            self.collect_output_percepts(clause, &mut percepts);
            for percept in percepts {
                *counts.entry(percept).or_insert(0_usize) += 1;
            }
        }
        counts.into_iter().filter_map(|(percept, count)| (count > 1).then_some(percept)).collect()
    }

    /// Instantiates any ordinary Concept template from one correlated completion.
    pub fn instantiate_completion(&mut self, template: &ConceptId, completion: &Completion) -> Option<ConceptId> {
        if !self.owns(template) || completion.assignment.iter().any(|(percept, candidate)| !self.owns(percept) || !self.owns(candidate)) {
            return None;
        }
        self.instantiate_completion_inner(template, &completion.assignment)
    }

    /// Weighs every projected value by the derivations of the complete rows
    /// that project it.
    ///
    /// A derivation weighs its factor times the counts of its distinct
    /// sources, so a source proving several clauses counts once while sources
    /// joined from separate experiences multiply. Alternative routes through
    /// the same sources prove the same derivation of a row only once. Each
    /// value's derivations are grouped by grade, factor, and sources, and
    /// their weights add across rows.
    pub(super) fn completion_projection_support(&mut self, result: &CompletionResult, template: &ConceptId) -> Option<CompletionProjectionSupport> {
        self.completion_support_by(result, |pangine, completion| pangine.instantiate_completion_inner(template, &completion.assignment))
    }

    /// Weighs every projected value with both its legacy signed [`Relevance`]
    /// weight and its exact [`BipolarEvidence`] semiring count pair.
    pub(super) fn completion_projection_support_entries(
        &mut self,
        result: &CompletionResult,
        template: &ConceptId,
    ) -> Option<CompletionProjectionSupportEntries> {
        self.completion_support_entries_by(result, |pangine, completion| pangine.instantiate_completion_inner(template, &completion.assignment))
    }

    // Weighs the derivations of every complete row under the value it gives.
    fn completion_support_by<K: Ord>(
        &mut self,
        result: &CompletionResult,
        value: impl FnMut(&mut Self, &Completion) -> Option<K>,
    ) -> Option<CompletionSupport<K>> {
        let entries = self.completion_support_entries_by(result, value)?;
        Some(
            entries
                .into_iter()
                .map(|(candidate, derivations)| (candidate, derivations.into_iter().map(|(key, (weight, _))| (key, weight)).collect()))
                .collect(),
        )
    }

    fn completion_support_entries_by<K: Ord>(
        &mut self,
        result: &CompletionResult,
        mut value: impl FnMut(&mut Self, &Completion) -> Option<K>,
    ) -> Option<CompletionSupportEntries<K>> {
        let mut support = CompletionSupportEntries::<K>::new();
        let mut weighed = BTreeSet::new();
        for completion in &result.completions {
            let candidate = value(self, completion)?;
            let candidate_support = support.entry(candidate).or_default();
            for (grade, factor, evidence, _, _) in completion.derivations() {
                let sources = evidence.iter().map(|fragment| fragment.question_source().clone()).collect::<BTreeSet<_>>();
                if !weighed.insert((&completion.assignment, grade, factor, sources.clone())) {
                    continue;
                }
                let weight = sources.iter().try_fold(factor, |weight, source| weight.checked_mul(source.relevance))?;
                let joined_bipolar = sources.iter().try_fold(BipolarEvidence::ONE, |acc, source| acc.checked_join(source.evidence))?;
                let scaled_bipolar = joined_bipolar.scale_by_relevance(factor)?;
                let total = candidate_support.entry((grade, factor, sources)).or_insert((Relevance::EMPTY, BipolarEvidence::ZERO));
                total.0 = total.0.checked_add(weight)?;
                total.1 = total.1.checked_add(scaled_bipolar)?;
            }
        }
        Some(support)
    }

    /// Collects the generalized name alignments and optional schema Concept
    /// behind every projected derivation key without altering weights or source
    /// deduplication.
    pub(super) fn completion_projection_metadata(&mut self, result: &CompletionResult, template: &ConceptId) -> Option<ProjectionMetadata> {
        let mut grouped = BTreeMap::<(ConceptId, DerivationKey), (BTreeSet<CompletionAlignment>, Option<ConceptId>)>::new();
        for completion in &result.completions {
            let candidate = self.instantiate_completion_inner(template, &completion.assignment)?;
            for (grade, factor, evidence, alignments, schema) in completion.derivations() {
                if alignments.is_empty() && schema.is_none() {
                    continue;
                }
                let sources = evidence.iter().map(|fragment| fragment.question_source().clone()).collect::<BTreeSet<_>>();
                let entry = grouped.entry((candidate.clone(), (grade, factor, sources))).or_default();
                entry.0.extend(alignments.iter().cloned());
                if entry.1.is_none() {
                    entry.1 = schema.cloned();
                }
            }
        }
        Some(grouped.into_iter().map(|(key, (alignments, schema))| (key, (alignments.into_iter().collect(), schema))).collect())
    }

    /// Reads each projected value's probability.
    ///
    /// Positive-only answers keep exact relative-frequency shares (and
    /// Witten-Bell interpolation over complete rows for graded `@~` answers).
    /// Bipolar answers (those carrying refuting `~-` source evidence) read each
    /// projected value's Beta posterior mean, using hierarchical
    /// Beta-Witten-Bell pooling across grades for `@~`.
    pub(super) fn projection_probabilities(&mut self, result: &CompletionResult, template: &ConceptId) -> Option<BTreeMap<ConceptId, Probability>> {
        if result.is_bipolar() {
            let posteriors = self.bipolar_projection_posteriors(result, template)?;
            return Some(posteriors.into_iter().map(|(value, posterior)| (value, posterior.probability)).collect());
        }
        if result.completions.iter().all(Completion::is_exact) {
            return interpolated_probabilities(&self.completion_projection_support(result, template)?);
        }
        let rows = self.completion_support_by(result, |_, completion| Some(completion.assignment.clone()))?;
        let mut projected = BTreeMap::<ConceptId, Vec<Probability>>::new();
        for (assignment, probability) in interpolated_probabilities(&rows)? {
            let value = self.instantiate_completion_inner(template, &assignment)?;
            projected.entry(value).or_default().push(probability);
        }
        summed_probabilities(&projected)
    }

    /// Computes each projected value's Beta posterior `(alpha, beta, probability)`
    /// from its exact `(pos, neg)` evidence across completion grades.
    pub(super) fn bipolar_projection_posteriors(&mut self, result: &CompletionResult, template: &ConceptId) -> Option<BTreeMap<ConceptId, BipolarPosterior>> {
        let support = self.completion_projection_support_entries(result, template)?;
        bipolar_posteriors(&support)
    }

    /// Reads each projected value's open-world probability together with the
    /// Good-Turing novelty probability reserved for an unseen outcome.
    pub(super) fn open_world_projection_probabilities(
        &mut self,
        result: &CompletionResult,
        template: &ConceptId,
    ) -> Option<(BTreeMap<ConceptId, Probability>, Probability)> {
        if result.completions.iter().all(Completion::is_exact) {
            return interpolated_open_world(&self.completion_projection_support(result, template)?);
        }
        let rows = self.completion_support_by(result, |_, completion| Some(completion.assignment.clone()))?;
        let (row_seen, novel) = interpolated_open_world(&rows)?;
        let mut projected = BTreeMap::<ConceptId, Vec<Probability>>::new();
        for (assignment, probability) in row_seen {
            let value = self.instantiate_completion_inner(template, &assignment)?;
            projected.entry(value).or_default().push(probability);
        }
        Some((summed_probabilities(&projected)?, novel))
    }

    /// Reads each projected value's probability using explicit-scope
    /// Kneser-Ney normalized continuation weighting over `context_entity`.
    pub(super) fn continuation_projection_probabilities(
        &mut self,
        result: &CompletionResult,
        template: &ConceptId,
        context_entity: &ConceptId,
    ) -> Option<BTreeMap<ConceptId, Probability>> {
        self.get_entity(context_entity)?;
        let mut same_by_grade = BTreeMap::<CompletionGrade, BTreeMap<ConceptId, i128>>::new();
        let mut cross_by_grade = BTreeMap::<CompletionGrade, BTreeMap<ConceptId, BTreeMap<ConceptId, i128>>>::new();
        let mut backoff = BTreeMap::<ConceptId, i128>::new();
        let mut weighed = BTreeSet::new();

        for completion in &result.completions {
            let candidate = self.instantiate_completion_inner(template, &completion.assignment)?;
            for (grade, factor, evidence, alignments, _) in completion.derivations() {
                let sources = evidence.iter().map(|fragment| fragment.question_source().clone()).collect::<BTreeSet<_>>();
                if !weighed.insert((&completion.assignment, grade, factor, sources.clone())) {
                    continue;
                }
                let weight = sources.iter().try_fold(factor, |weight, source| weight.checked_mul(source.relevance))?;
                let count = i128::from(weight.count());
                if count <= 0 {
                    continue;
                }
                if grade == CompletionGrade::GlobalBackoff {
                    let entry = backoff.entry(candidate.clone()).or_insert(0);
                    *entry = entry.checked_add(count)?;
                } else if let Some(substituted_context) =
                    alignments.iter().find(|alignment| alignment.question() == context_entity).map(CompletionAlignment::case_value)
                {
                    let entry = cross_by_grade.entry(grade).or_default().entry(substituted_context.clone()).or_default().entry(candidate.clone()).or_insert(0);
                    *entry = entry.checked_add(count)?;
                } else {
                    let same_entry = same_by_grade.entry(grade).or_default().entry(candidate.clone()).or_insert(0);
                    *same_entry = same_entry.checked_add(count)?;
                    let cross_entry = cross_by_grade.entry(grade).or_default().entry(context_entity.clone()).or_default().entry(candidate.clone()).or_insert(0);
                    *cross_entry = cross_entry.checked_add(count)?;
                }
            }
        }

        let mut levels = Vec::new();
        let mut prev_same: Option<BTreeMap<ConceptId, i128>> = None;
        for &grade in same_by_grade.keys() {
            let mut cumulative = BTreeMap::<ConceptId, i128>::new();
            for (&dg, counts) in &same_by_grade {
                if dg <= grade {
                    for (value, &count) in counts {
                        let entry = cumulative.entry(value.clone()).or_insert(0);
                        *entry = entry.checked_add(count)?;
                    }
                }
            }
            if !cumulative.is_empty() && prev_same.as_ref() != Some(&cumulative) {
                prev_same = Some(cumulative.clone());
                levels.push(ContinuationLevel::Raw(cumulative));
            }
        }

        let mut prev_cross: Option<BTreeMap<ConceptId, BTreeMap<ConceptId, i128>>> = None;
        for &grade in cross_by_grade.keys() {
            let mut cumulative = BTreeMap::<ConceptId, BTreeMap<ConceptId, i128>>::new();
            for (&dg, contexts) in &cross_by_grade {
                if dg <= grade {
                    for (context, counts) in contexts {
                        let ctx_map = cumulative.entry(context.clone()).or_default();
                        for (value, &count) in counts {
                            let entry = ctx_map.entry(value.clone()).or_insert(0);
                            *entry = entry.checked_add(count)?;
                        }
                    }
                }
            }
            if !cumulative.is_empty() && prev_cross.as_ref() != Some(&cumulative) {
                let contexts = cumulative.values().cloned().collect::<Vec<_>>();
                prev_cross = Some(cumulative);
                levels.push(ContinuationLevel::Normalized(contexts));
            }
        }

        if !backoff.is_empty() {
            levels.push(ContinuationLevel::Raw(backoff));
        }

        interpolated_continuation(&levels)
    }

    pub(super) fn materialize_completion_rows(&mut self, result: &CompletionResult) -> Option<ConceptId> {
        self.materialize_completion_rows_for(result, &result.question)
    }

    pub(super) fn materialize_completion_rows_for(&mut self, result: &CompletionResult, template: &ConceptId) -> Option<ConceptId> {
        let mut rows = ConceptMap::new();
        for completion in &result.completions {
            let row = self.instantiate_completion_inner(template, &completion.assignment)?;
            self.add_union_concept(&mut rows, row, false, Relevance::DEFAULT)?;
        }
        self.reference_map(&rows)
    }

    pub(super) fn materialize_completion_projection(&mut self, result: &CompletionResult, template: &ConceptId) -> Option<ConceptId> {
        self.try_materialize_completion_projection(result, template).flatten()
    }

    pub(super) fn try_materialize_completion_projection(&mut self, result: &CompletionResult, template: &ConceptId) -> Option<Option<ConceptId>> {
        let mut candidates = ConceptMap::new();
        if result.completions.iter().all(Completion::is_exact) {
            for (candidate, derivations) in self.completion_projection_support(result, template)? {
                let strength = projection_strength(&derivations)?;
                self.add_union_concept(&mut candidates, candidate, false, strength)?;
            }
        } else {
            // A graded projection shows its interpolated probabilities as
            // whole-number shares over their common denominator, so reading the
            // shares gives the probabilities back. Shares too large for 64-bit
            // evidence counts become millionths.
            for (candidate, share) in displayed_shares(&self.projection_probabilities(result, template)?) {
                self.add_union_concept(&mut candidates, candidate, false, Relevance::new(share))?;
            }
        }
        Some(self.reference_map(&candidates))
    }

    pub(super) fn choose_completion_result(
        &mut self,
        result: &CompletionResult,
        template: &ConceptId,
        choice: Choice,
    ) -> Option<(ConceptId, CompletionResult)> {
        let selected = if matches!(choice, Choice::Conservative(_)) || result.is_bipolar() {
            let posteriors = self.bipolar_projection_posteriors(result, template)?;
            self.select_bipolar_candidate(posteriors, choice)?
        } else {
            let probabilities = self.projection_probabilities(result, template)?;
            self.select_projection_candidate(probabilities, choice)?
        };
        let mut result = result.clone();
        result.completions.retain(|completion| self.instantiate_completion_inner(template, &completion.assignment).as_ref() == Some(&selected));
        (!result.completions.is_empty()).then_some((selected, result))
    }

    fn source_view_completions(&mut self, source: &ConceptId, question: &ConceptId) -> BTreeSet<StructuralCompletion> {
        let mut ordered_path = Vec::new();
        self.structural_completions(source, question, &mut ordered_path)
    }

    fn structural_completions(&mut self, source: &ConceptId, question: &ConceptId, ordered_path: &mut Vec<usize>) -> BTreeSet<StructuralCompletion> {
        if self.is_percept(question) {
            return BTreeSet::from([StructuralCompletion {
                assignment: ProjectionAssignment::from([(question.clone(), source.clone())]),
                binding_paths: BTreeMap::from([(question.clone(), BTreeSet::from([ordered_path.clone()]))]),
                remainders: BTreeSet::new(),
            }]);
        }
        if source == question {
            return exact_structural_completion();
        }

        // A coefficient-bearing Concept can contain an ordinary structural
        // question, but the wrapper itself must match exactly. Do not turn a
        // coefficient difference into a remainder, occurrence count, or score.
        if let (Some((source_relevance, source_operand)), Some((question_relevance, question_operand))) =
            (source.0.coefficient_operand(), question.0.coefficient_operand())
        {
            if source_relevance != question_relevance {
                return BTreeSet::new();
            }
            return self.structural_completions(source_operand, question_operand, ordered_path);
        }

        match (&source.0.kind, &question.0.kind) {
            (ConceptKind::Named(source_name), ConceptKind::Named(question_name))
            | (ConceptKind::Entity(source_name), ConceptKind::Entity(question_name))
            | (ConceptKind::EntityVar(source_name), ConceptKind::EntityVar(question_name))
            | (ConceptKind::VocabVar(source_name), ConceptKind::VocabVar(question_name)) => {
                if source_name == question_name {
                    exact_structural_completion()
                } else {
                    BTreeSet::new()
                }
            }
            (ConceptKind::Ordered { components: source_components }, ConceptKind::Ordered { components: question_components }) => {
                if source_components.len() != question_components.len() {
                    return BTreeSet::new();
                }

                let pairs = source_components.iter().zip(question_components).map(|(source, question)| (source.clone(), question.clone())).collect::<Vec<_>>();
                let mut products = exact_structural_completion();
                for (position, (source_component, question_component)) in pairs.into_iter().enumerate() {
                    ordered_path.push(position);
                    let component = self.structural_completions(&source_component, &question_component, ordered_path);
                    ordered_path.pop();
                    products = multiply_structural_completions(&products, &component);
                    if products.is_empty() {
                        break;
                    }
                }
                products
            }
            (ConceptKind::Unordered, ConceptKind::Unordered) => self.unordered_completions(source, question, ordered_path),
            _ => BTreeSet::new(),
        }
    }

    fn unordered_completions(&mut self, source: &ConceptId, question: &ConceptId, ordered_path: &[usize]) -> BTreeSet<StructuralCompletion> {
        if source.0.subconcepts.values().any(|relevance| *relevance != Relevance::DEFAULT)
            || question.0.subconcepts.values().any(|relevance| *relevance != Relevance::DEFAULT)
        {
            return BTreeSet::new();
        }

        let source_members = source.0.subconcepts.keys().cloned().collect::<Vec<_>>();
        let question_members = question.0.subconcepts.keys().cloned().collect::<Vec<_>>();
        let question_outputs = question_members.iter().filter(|concept| self.is_percept(concept)).cloned().collect::<Vec<_>>();
        let question_fixed = question_members.iter().filter(|concept| !self.is_percept(concept)).cloned().collect::<Vec<_>>();
        let mut completions = BTreeSet::new();

        if question_fixed.len() <= source_members.len() {
            for injection in self.inject_members(&question_fixed, &source_members, true, ordered_path) {
                let remaining = unused_members(&source_members, &injection.used_candidates);
                if question_outputs.is_empty() {
                    let mut completion = injection.completion;
                    self.add_completion_remainder(&mut completion, CompletionRemainderSide::Source, ordered_path, &remaining);
                    insert_structural_completion(&mut completions, completion);
                } else if question_outputs.len() == 1 {
                    let Some(remainder) = self.reference_completion_members(&remaining) else {
                        continue;
                    };
                    let output = &question_outputs[0];
                    let output_assignment = ProjectionAssignment::from([(output.clone(), remainder)]);
                    let Some(assignment) = Self::merge_projection_assignments(&injection.completion.assignment, &output_assignment) else {
                        continue;
                    };
                    let mut binding_paths = injection.completion.binding_paths;
                    binding_paths.entry(output.clone()).or_default().insert(ordered_path.to_vec());
                    insert_structural_completion(
                        &mut completions,
                        StructuralCompletion { assignment, binding_paths, remainders: injection.completion.remainders },
                    );
                } else if remaining.len() == question_outputs.len() {
                    for outputs in self.inject_members(&question_outputs, &remaining, true, ordered_path) {
                        let Some(assignment) = Self::merge_projection_assignments(&injection.completion.assignment, &outputs.completion.assignment) else {
                            continue;
                        };
                        let binding_paths = merge_binding_paths(&injection.completion.binding_paths, &outputs.completion.binding_paths);
                        let mut remainders = injection.completion.remainders.clone();
                        remainders.extend(outputs.completion.remainders);
                        insert_structural_completion(&mut completions, StructuralCompletion { assignment, binding_paths, remainders });
                    }
                }
            }
        }

        if question_outputs.is_empty() && source_members.len() <= question_fixed.len() {
            for injection in self.inject_members(&source_members, &question_fixed, false, ordered_path) {
                let remaining = unused_members(&question_fixed, &injection.used_candidates);
                let mut completion = injection.completion;
                self.add_completion_remainder(&mut completion, CompletionRemainderSide::Question, ordered_path, &remaining);
                insert_structural_completion(&mut completions, completion);
            }
        }

        completions
    }

    fn inject_members(
        &mut self,
        patterns: &[ConceptId],
        candidates: &[ConceptId],
        patterns_are_questions: bool,
        ordered_path: &[usize],
    ) -> BTreeSet<Injection> {
        let mut injections = BTreeSet::from([Injection { completion: StructuralCompletion::default(), used_candidates: BTreeSet::new() }]);
        for pattern in patterns {
            let mut next = BTreeSet::new();
            for injection in injections {
                for (candidate_index, candidate) in candidates.iter().enumerate() {
                    if injection.used_candidates.contains(&candidate_index) {
                        continue;
                    }
                    let mut path = ordered_path.to_vec();
                    let matches = if patterns_are_questions {
                        self.structural_completions(candidate, pattern, &mut path)
                    } else {
                        self.structural_completions(pattern, candidate, &mut path)
                    };
                    for matched in matches {
                        let Some(assignment) = Self::merge_projection_assignments(&injection.completion.assignment, &matched.assignment) else {
                            continue;
                        };
                        let binding_paths = merge_binding_paths(&injection.completion.binding_paths, &matched.binding_paths);
                        let mut remainders = injection.completion.remainders.clone();
                        remainders.extend(matched.remainders);
                        let mut used_candidates = injection.used_candidates.clone();
                        used_candidates.insert(candidate_index);
                        insert_injection(&mut next, Injection { completion: StructuralCompletion { assignment, binding_paths, remainders }, used_candidates });
                    }
                }
            }
            injections = next;
            if injections.is_empty() {
                break;
            }
        }
        injections
    }

    fn add_completion_remainder(
        &mut self,
        completion: &mut StructuralCompletion,
        side: CompletionRemainderSide,
        ordered_path: &[usize],
        members: &[ConceptId],
    ) {
        if let Some(concept) = self.reference_completion_members(members) {
            completion.remainders.insert(CompletionRemainder { side, ordered_path: ordered_path.to_vec(), concept });
        }
    }

    fn reference_completion_members(&mut self, members: &[ConceptId]) -> Option<ConceptId> {
        let map = members.iter().cloned().map(|concept| (concept, Relevance::DEFAULT)).collect::<ConceptMap>();
        self.reference_map(&map)
    }

    fn instantiate_completion_inner(&mut self, template: &ConceptId, assignment: &ProjectionAssignment) -> Option<ConceptId> {
        if self.is_percept(template) {
            return assignment.get(template).cloned();
        }

        match &template.0.kind {
            ConceptKind::Named(_) | ConceptKind::Entity(_) | ConceptKind::EntityVar(_) | ConceptKind::VocabVar(_) => Some(template.clone()),
            ConceptKind::Percept { .. } => None,
            ConceptKind::Ordered { components } => {
                let components = components.clone();
                let instantiated = components.iter().map(|component| self.instantiate_completion_inner(component, assignment)).collect::<Option<Vec<_>>>()?;
                Some(self.reference_ordered(instantiated))
            }
            ConceptKind::Unordered => {
                let entries = template.0.subconcepts.clone();
                let mut map = ConceptMap::new();
                for (concept, relevance) in entries {
                    let concept = self.instantiate_completion_inner(&concept, assignment)?;
                    self.add_union_concept(&mut map, concept, false, relevance)?;
                }
                self.reference_map(&map)
            }
        }
    }
}

/// Generalized alignments and optional schema Concept grouped by projected derivation.
pub(super) type ProjectionMetadata = BTreeMap<(ConceptId, DerivationKey), (Vec<CompletionAlignment>, Option<ConceptId>)>;

/// Returns a projected value's evidence count: the sum of its derivation weights.
pub(super) fn projection_strength(derivations: &BTreeMap<DerivationKey, Relevance>) -> Option<Relevance> {
    derivations.values().try_fold(Relevance::EMPTY, |strength, weight| strength.checked_add(*weight))
}

fn merged_alignments(left: &[CompletionAlignment], right: &[CompletionAlignment]) -> Vec<CompletionAlignment> {
    let mut alignments = left.to_vec();
    alignments.extend(right.iter().cloned());
    alignments.sort();
    alignments.dedup();
    alignments
}

fn active_completion_assignment(completion: &Completion, outputs: &BTreeSet<ConceptId>) -> ProjectionAssignment {
    completion.assignment.iter().filter(|(percept, _)| outputs.contains(*percept)).map(|(percept, value)| (percept.clone(), value.clone())).collect()
}

fn joined_evidence(left: &[CompletionEvidence], right: &[CompletionEvidence], active_outputs: &BTreeSet<ConceptId>) -> Option<Vec<CompletionEvidence>> {
    let mut evidence = left.to_vec();
    evidence.extend(right.iter().cloned());
    evidence.sort();
    evidence.dedup();
    if !refresh_completion_evidence_routes(&mut evidence, active_outputs) {
        return None;
    }
    evidence.sort();
    evidence.dedup();
    Some(evidence)
}

fn refresh_completion_evidence_routes(evidence: &mut [CompletionEvidence], active_outputs: &BTreeSet<ConceptId>) -> bool {
    let mut percept_counts = BTreeMap::new();
    for fragment in evidence.iter() {
        for percept in fragment.source.assignment.keys().filter(|percept| active_outputs.contains(*percept)) {
            *percept_counts.entry(percept.clone()).or_insert(0_usize) += 1;
        }
    }
    let shared_percepts = percept_counts.into_iter().filter_map(|(percept, count)| (count > 1).then_some(percept)).collect::<BTreeSet<_>>();
    let sources = evidence.iter().map(|fragment| fragment.source.source_view.source.clone()).collect::<BTreeSet<_>>();

    for source in sources {
        let mut source_route_products = BTreeSet::from([CompletionRoute::default()]);
        for fragment in evidence.iter().filter(|fragment| fragment.source.source_view.source == source) {
            let constraints = source_route_constraints(&fragment.source.source_view.routes, &shared_percepts);
            source_route_products = join_source_route_relations(&source_route_products, &constraints);
        }
        if source_route_products.is_empty() {
            return false;
        }
        for fragment in evidence.iter_mut().filter(|fragment| fragment.source.source_view.source == source) {
            Rc::make_mut(&mut fragment.source).source_route_products = source_route_products.clone();
        }
    }
    true
}

/// Upper bound on cross-experience Cartesian combinations evaluated for
/// `Composed` rows so multi-clause questions never blow up combinatorially.
const MAX_COMPOSED_PRODUCTS: usize = 1_024;

// Joins clauses by Percept-connected groups. Exact rows always require groups
// to connect through shared `QuestionSource`s, so independent groups never
// form an exponential cross-experience Cartesian product for `@`.
fn join_question_clauses(
    question: &ConceptId,
    mut clause_evidence: impl FnMut(&ConceptId) -> BTreeSet<CompletionEvidence>,
    allow_composed: bool,
) -> BTreeSet<Completion> {
    let groups = question_clause_groups(question);
    if groups.len() <= 1 {
        return join_clauses(&question_clauses(question), clause_evidence);
    }

    let mut group_rows = Vec::with_capacity(groups.len());
    for group in &groups {
        let rows = join_clauses(group, &mut clause_evidence);
        if rows.is_empty() {
            return BTreeSet::new();
        }
        group_rows.push(rows);
    }

    let total_product = group_rows.iter().try_fold(1_usize, |acc, rows| acc.checked_mul(rows.len()));
    if allow_composed && total_product.is_some_and(|count| count <= MAX_COMPOSED_PRODUCTS) {
        let mut products = group_rows.remove(0);
        for rows in group_rows {
            products = join_group_completions(products, &rows, false);
            if products.is_empty() {
                break;
            }
        }
        return products;
    }

    // Exact-only connected-source join across independent groups:
    // separate multi-source groups from single-source groups (where every row
    // carries a single `QuestionSource` and therefore cannot bridge sources).
    let mut multi_groups = Vec::new();
    let mut single_groups = Vec::new();
    for rows in group_rows {
        if rows.iter().all(|row| completion_sources(row).len() == 1) {
            let mut by_source = BTreeMap::<QuestionSource, Vec<Completion>>::new();
            for row in rows {
                if let Some(source) = completion_sources(&row).into_iter().next() {
                    by_source.entry(source).or_default().push(row);
                }
            }
            single_groups.push(by_source);
        } else {
            multi_groups.push(rows);
        }
    }

    if multi_groups.is_empty() {
        // Every group is single-source, so an exact row must come from one
        // `QuestionSource` present in every group.
        single_groups.sort_by_key(BTreeMap::len);
        let Some((smallest, rest)) = single_groups.split_first() else {
            return BTreeSet::new();
        };
        let mut exact = BTreeSet::new();
        for (source, seed_rows) in smallest {
            if !rest.iter().all(|group| group.contains_key(source)) {
                continue;
            }
            let mut products: BTreeSet<Completion> = seed_rows.iter().cloned().collect();
            for group in rest {
                products = join_group_completions(products, &group[source], false);
                if products.is_empty() {
                    break;
                }
            }
            exact.extend(products);
        }
        return exact;
    }

    let mut products = multi_groups.remove(0);
    for rows in multi_groups {
        products = join_group_completions(products, &rows, true);
        if products.is_empty() {
            return BTreeSet::new();
        }
    }
    for single in &single_groups {
        let mut next = BTreeSet::new();
        for product in products {
            let active_sources = completion_sources(&product);
            let matching: Vec<Completion> = active_sources.iter().filter_map(|source| single.get(source)).flatten().cloned().collect();
            if !matching.is_empty() {
                next.extend(join_group_completions(BTreeSet::from([product]), &matching, false));
            }
        }
        products = next;
        if products.is_empty() {
            break;
        }
    }
    products
}

fn completion_sources(completion: &Completion) -> BTreeSet<QuestionSource> {
    completion.evidence.iter().map(|fragment| fragment.source.source_view.source.clone()).collect()
}

fn join_group_completions<'a>(
    products: BTreeSet<Completion>,
    other_rows: impl IntoIterator<Item = &'a Completion>,
    require_shared_source: bool,
) -> BTreeSet<Completion> {
    let other_rows: Vec<&Completion> = other_rows.into_iter().collect();
    let mut next = BTreeSet::new();
    for product in products {
        let product_sources = if require_shared_source { Some(completion_sources(&product)) } else { None };
        for other in &other_rows {
            if let Some(sources) = &product_sources {
                if sources.is_disjoint(&completion_sources(other)) {
                    continue;
                }
            }
            let Some(assignment) = Pangine::merge_projection_assignments(&product.assignment, &other.assignment) else {
                continue;
            };
            let mut joined = BTreeSet::from([Completion {
                assignment: product.assignment.clone(),
                evidence: product.evidence.clone(),
                adjustments: Vec::new(),
                grade: CompletionGrade::Exact,
                alignments: Vec::new(),
                schema: None,
            }]);
            for fragment in &other.evidence {
                joined = join_clause_evidence(joined, &BTreeSet::from([fragment.clone()]));
                if joined.is_empty() {
                    break;
                }
            }
            for mut row in joined {
                row.assignment = assignment.clone();
                next.insert(row);
            }
        }
    }
    next
}

// Joins the clauses in question order, asking for each clause's evidence only
// while rows remain.
fn join_clauses(clauses: &[ConceptId], mut clause_evidence: impl FnMut(&ConceptId) -> BTreeSet<CompletionEvidence>) -> BTreeSet<Completion> {
    let mut products = BTreeSet::from([Completion {
        assignment: ProjectionAssignment::new(),
        evidence: Vec::new(),
        adjustments: Vec::new(),
        grade: CompletionGrade::Exact,
        alignments: Vec::new(),
        schema: None,
    }]);
    for clause in clauses {
        products = join_clause_evidence(products, &clause_evidence(clause));
        if products.is_empty() {
            break;
        }
    }
    products
}

// Extends every row with each compatible fragment proving the next clause.
// Fragments from one source must agree on the routes through that source.
fn join_clause_evidence(products: BTreeSet<Completion>, clause_evidence: &BTreeSet<CompletionEvidence>) -> BTreeSet<Completion> {
    let mut next = BTreeSet::new();
    for product in products {
        for evidence in clause_evidence {
            let Some(assignment) = Pangine::merge_projection_assignments(&product.assignment, &evidence.source.assignment) else {
                continue;
            };
            let mut joined_evidence = product.evidence.clone();
            let existing_routes = joined_evidence
                .iter()
                .find(|joined| joined.source.source_view.source == evidence.source.source_view.source)
                .map(|joined| &joined.source.source_route_products);
            let source_route_products = match existing_routes {
                Some(existing_routes) => join_source_route_relations(existing_routes, &evidence.source.source_route_products),
                None => evidence.source.source_route_products.clone(),
            };
            if source_route_products.is_empty() {
                continue;
            }
            for joined in &mut joined_evidence {
                if joined.source.source_view.source == evidence.source.source_view.source {
                    Rc::make_mut(&mut joined.source).source_route_products = source_route_products.clone();
                }
            }
            let mut evidence = evidence.clone();
            Rc::make_mut(&mut evidence.source).source_route_products = source_route_products;
            joined_evidence.push(evidence);
            next.insert(Completion {
                assignment,
                evidence: joined_evidence,
                adjustments: Vec::new(),
                grade: CompletionGrade::Exact,
                alignments: Vec::new(),
                schema: None,
            });
        }
    }
    next
}

/// Merges schema-derived and concrete fallback completions, deduplicating each
/// single-source experience to its single finest [`CompletionGrade`] and
/// excluding sources already proven at [`CompletionGrade::Exact`].
pub(super) fn merge_finest_completions_by_source(
    schema_rows: Vec<Completion>,
    fallback_rows: Vec<Completion>,
    exact_sources: &BTreeSet<QuestionSource>,
) -> Vec<Completion> {
    let mut best_by_source = BTreeMap::<QuestionSource, (CompletionGrade, Vec<Completion>)>::new();
    let mut passthrough = Vec::new();

    for completion in schema_rows.into_iter().chain(fallback_rows) {
        if completion.evidence.len() != 1 {
            passthrough.push(completion);
            continue;
        }
        let source = completion.evidence[0].question_source().clone();
        if exact_sources.contains(&source) {
            continue;
        }
        let grade = completion.grade;
        match best_by_source.entry(source) {
            std::collections::btree_map::Entry::Vacant(slot) => {
                slot.insert((grade, vec![completion]));
            }
            std::collections::btree_map::Entry::Occupied(mut slot) => match grade.cmp(&slot.get().0) {
                Ordering::Less => *slot.get_mut() = (grade, vec![completion]),
                Ordering::Equal => slot.get_mut().1.push(completion),
                Ordering::Greater => {}
            },
        }
    }

    passthrough.extend(best_by_source.into_values().flat_map(|(_, rows)| rows));
    passthrough
}

pub(super) fn question_clauses(question: &ConceptId) -> Vec<ConceptId> {
    if matches!(question.0.kind, ConceptKind::Unordered)
        && question.0.subconcepts.len() > 1
        && question.0.subconcepts.values().all(|relevance| *relevance == Relevance::DEFAULT)
        && question.0.subconcepts.keys().all(|concept| matches!(concept.0.kind, ConceptKind::Ordered { .. }))
    {
        return question.0.subconcepts.keys().cloned().collect();
    }
    vec![question.clone()]
}

fn question_clause_groups(question: &ConceptId) -> Vec<Vec<ConceptId>> {
    let mut groups: Vec<(BTreeSet<ConceptId>, Vec<ConceptId>)> = Vec::new();
    for clause in question_clauses(question) {
        let mut percepts = BTreeSet::new();
        collect_question_percepts(&clause, &mut percepts);
        let mut clauses = vec![clause];
        let mut index = 0;
        while index < groups.len() {
            if percepts.is_disjoint(&groups[index].0) {
                index += 1;
                continue;
            }

            let (group_percepts, group_clauses) = groups.remove(index);
            percepts.extend(group_percepts);
            clauses.extend(group_clauses);
        }
        clauses.sort();
        groups.push((percepts, clauses));
    }
    groups.sort_by(|left, right| left.1.cmp(&right.1));
    groups.into_iter().map(|(_, clauses)| clauses).collect()
}

fn collect_question_percepts(concept: &ConceptId, percepts: &mut BTreeSet<ConceptId>) {
    if matches!(concept.0.kind, ConceptKind::Percept { .. }) {
        percepts.insert(concept.clone());
        return;
    }

    for (child, _) in concept.0.children() {
        collect_question_percepts(child, percepts);
    }
}

// Repeated Percepts connect clauses within each group. A complete source that
// participates in several groups connects those groups without flattening the
// other remembered experiences into one pool.
fn completion_sources_connect_clause_groups(completion: &Completion, group_by_clause: &BTreeMap<ConceptId, usize>, group_count: usize) -> bool {
    if group_count < 2 {
        return true;
    }

    let mut groups_by_source = BTreeMap::<QuestionSource, BTreeSet<usize>>::new();
    for evidence in &completion.evidence {
        let Some(group) = group_by_clause.get(&evidence.source.clause) else {
            return false;
        };
        groups_by_source.entry(evidence.source.source_view.source.clone()).or_default().insert(*group);
    }

    let mut connected_groups = BTreeSet::from([0]);
    loop {
        let previous_count = connected_groups.len();
        for source_groups in groups_by_source.values() {
            if !connected_groups.is_disjoint(source_groups) {
                connected_groups.extend(source_groups);
            }
        }
        if connected_groups.len() == previous_count {
            break;
        }
    }
    connected_groups.len() == group_count
}

pub(super) fn join_source_route_relations(left: &BTreeSet<CompletionRoute>, right: &BTreeSet<CompletionRoute>) -> BTreeSet<CompletionRoute> {
    let mut products = BTreeSet::new();
    for left in left {
        for right in right {
            if left.selected_entries.iter().any(|(container, entry)| right.selected_entries.get(container).is_some_and(|other| other != entry)) {
                continue;
            }
            let mut product = left.clone();
            let mut compatible = true;
            for (percept, right_origins) in &right.binding_origins {
                if let Some(left_origins) = product.binding_origins.get_mut(percept) {
                    left_origins.retain(|origin| right_origins.contains(origin));
                    if left_origins.is_empty() {
                        compatible = false;
                        break;
                    }
                } else {
                    product.binding_origins.insert(percept.clone(), right_origins.clone());
                }
            }
            if !compatible {
                continue;
            }
            product.coefficient_ancestors.extend(right.coefficient_ancestors.iter().cloned());
            product.selected_entries.extend(right.selected_entries.iter().map(|(container, entry)| (container.clone(), entry.clone())));
            product.ordered_windows.extend(right.ordered_windows.iter().cloned());
            products.insert(product);
        }
    }
    products
}

fn exact_structural_completion() -> BTreeSet<StructuralCompletion> {
    BTreeSet::from([StructuralCompletion::default()])
}

fn multiply_structural_completions(left: &BTreeSet<StructuralCompletion>, right: &BTreeSet<StructuralCompletion>) -> BTreeSet<StructuralCompletion> {
    let mut products = BTreeSet::new();
    for left in left {
        for right in right {
            let Some(assignment) = Pangine::merge_projection_assignments(&left.assignment, &right.assignment) else {
                continue;
            };
            let binding_paths = merge_binding_paths(&left.binding_paths, &right.binding_paths);
            let mut remainders = left.remainders.clone();
            remainders.extend(right.remainders.iter().cloned());
            insert_structural_completion(&mut products, StructuralCompletion { assignment, binding_paths, remainders });
        }
    }
    products
}

fn merge_binding_paths(
    left: &BTreeMap<ConceptId, BTreeSet<Vec<usize>>>,
    right: &BTreeMap<ConceptId, BTreeSet<Vec<usize>>>,
) -> BTreeMap<ConceptId, BTreeSet<Vec<usize>>> {
    let mut merged = left.clone();
    for (percept, paths) in right {
        merged.entry(percept.clone()).or_default().extend(paths.iter().cloned());
    }
    merged
}

fn insert_structural_completion(completions: &mut BTreeSet<StructuralCompletion>, mut completion: StructuralCompletion) {
    if let Some(previous) = completions.take(&completion) {
        completion.binding_paths = merge_binding_paths(&previous.binding_paths, &completion.binding_paths);
    }
    completions.insert(completion);
}

fn insert_injection(injections: &mut BTreeSet<Injection>, mut injection: Injection) {
    if let Some(previous) = injections.take(&injection) {
        injection.completion.binding_paths = merge_binding_paths(&previous.completion.binding_paths, &injection.completion.binding_paths);
    }
    injections.insert(injection);
}

fn routes_with_binding_origins(routes: &BTreeSet<CompletionRoute>, binding_paths: &BTreeMap<ConceptId, BTreeSet<Vec<usize>>>) -> BTreeSet<CompletionRoute> {
    routes
        .iter()
        .map(|route| {
            let mut route = route.clone();
            for window in route.ordered_windows.clone() {
                for (percept, paths) in binding_paths {
                    for path in paths {
                        let (span_start, span_width, nested_path) = match path.split_first() {
                            Some((position, nested_path)) => (window.start + position, 1, nested_path.to_vec()),
                            None => (window.start, window.width, Vec::new()),
                        };
                        route.binding_origins.entry(percept.clone()).or_default().insert(CompletionBindingOrigin {
                            parent: window.parent.clone(),
                            parent_occurrence: window.parent_occurrence.clone(),
                            span_start,
                            span_width,
                            nested_path,
                        });
                    }
                }
            }
            route
        })
        .collect()
}

fn source_route_constraints(routes: &BTreeSet<CompletionRoute>, shared_percepts: &BTreeSet<ConceptId>) -> BTreeSet<CompletionRoute> {
    routes
        .iter()
        .map(|route| CompletionRoute {
            selected_entries: route.selected_entries.clone(),
            binding_origins: route
                .binding_origins
                .iter()
                .filter(|(percept, _)| shared_percepts.contains(*percept))
                .map(|(percept, origins)| (percept.clone(), origins.clone()))
                .collect(),
            ..CompletionRoute::default()
        })
        .collect()
}

fn unused_members(members: &[ConceptId], used: &BTreeSet<usize>) -> Vec<ConceptId> {
    members.iter().enumerate().filter(|(index, _)| !used.contains(index)).map(|(_, concept)| concept.clone()).collect()
}

#[cfg(test)]
mod evidence_tests;

#[cfg(test)]
mod route_tests {
    use super::*;

    #[test]
    fn route_relation_join_requires_one_globally_consistent_selection() {
        let mut pangine = Pangine::new();
        let container = pangine.reference_concept("[container]").unwrap().unwrap();
        let a = pangine.reference_concept("[A]").unwrap().unwrap();
        let b = pangine.reference_concept("[B]").unwrap().unwrap();
        let c = pangine.reference_concept("[C]").unwrap().unwrap();
        let relation = |entries: &[ConceptId]| {
            entries
                .iter()
                .map(|entry| CompletionRoute { selected_entries: BTreeMap::from([(container.clone(), entry.clone())]), ..CompletionRoute::default() })
                .collect::<BTreeSet<_>>()
        };
        let ab = relation(&[a.clone(), b.clone()]);
        let bc = relation(&[b.clone(), c.clone()]);
        let ac = relation(&[a, c]);

        assert!(!join_source_route_relations(&ab, &bc).is_empty());
        assert!(!join_source_route_relations(&bc, &ac).is_empty());
        assert!(!join_source_route_relations(&ab, &ac).is_empty());
        let first_two = join_source_route_relations(&ab, &bc);
        assert!(join_source_route_relations(&first_two, &ac).is_empty(), "pairwise-compatible fragments need not have one global source route");
    }

    #[test]
    fn singleton_route_relation_join_is_associative_commutative_and_idempotent() {
        let mut pangine = Pangine::new();
        let container = pangine.reference_concept("[container]").unwrap().unwrap();
        let entry = pangine.reference_concept("[entry]").unwrap().unwrap();
        let left_coefficient = pangine.reference_concept("x2[left]").unwrap().unwrap();
        let right_coefficient = pangine.reference_concept("x3[right]").unwrap().unwrap();
        let parent = pangine.reference_concept("[A]->[r]->[B]->[s]->[C]").unwrap().unwrap();
        let left = BTreeSet::from([CompletionRoute {
            coefficient_ancestors: BTreeSet::from([left_coefficient]),
            selected_entries: BTreeMap::from([(container.clone(), entry.clone())]),
            ordered_windows: BTreeSet::from([CompletionOrderedWindow { parent: parent.clone(), parent_occurrence: Vec::new(), start: 0, width: 3 }]),
            binding_origins: BTreeMap::new(),
        }]);
        let right = BTreeSet::from([CompletionRoute {
            coefficient_ancestors: BTreeSet::from([right_coefficient]),
            selected_entries: BTreeMap::from([(container, entry)]),
            ordered_windows: BTreeSet::from([CompletionOrderedWindow { parent, parent_occurrence: Vec::new(), start: 2, width: 3 }]),
            binding_origins: BTreeMap::new(),
        }]);

        let forward = join_source_route_relations(&left, &right);
        assert_eq!(forward, join_source_route_relations(&right, &left));
        assert_eq!(join_source_route_relations(&forward, &left), forward, "a singleton constraint relation is idempotent");
        assert_eq!(
            join_source_route_relations(&join_source_route_relations(&left, &right), &left),
            join_source_route_relations(&left, &join_source_route_relations(&right, &left))
        );
    }

    #[test]
    fn binding_origin_join_requires_one_globally_shared_occurrence() {
        let mut pangine = Pangine::new();
        let percept = pangine.reference_percept("shared-origin");
        let parent = pangine.reference_concept("[A]->[r]->[B]->[s]->[C]").unwrap().unwrap();
        let origin =
            |span_start| CompletionBindingOrigin { parent: parent.clone(), parent_occurrence: Vec::new(), span_start, span_width: 1, nested_path: Vec::new() };
        let relation = |positions: &[usize]| {
            BTreeSet::from([CompletionRoute {
                binding_origins: BTreeMap::from([(percept.clone(), positions.iter().copied().map(origin).collect())]),
                ..CompletionRoute::default()
            }])
        };
        let ab = relation(&[0, 1]);
        let bc = relation(&[1, 2]);
        let ac = relation(&[0, 2]);

        assert!(!join_source_route_relations(&ab, &bc).is_empty());
        assert!(!join_source_route_relations(&bc, &ac).is_empty());
        assert!(!join_source_route_relations(&ab, &ac).is_empty());
        assert!(join_source_route_relations(&join_source_route_relations(&ab, &bc), &ac).is_empty());
        assert!(join_source_route_relations(&ab, &join_source_route_relations(&bc, &ac)).is_empty());
    }
}

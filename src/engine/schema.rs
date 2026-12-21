//! Anchored connected partial structure mapping (`M4`), explicit BIC-pruned
//! Level-1/Level-2 Concept-schema consolidation (`consolidate` / `schemas`),
//! and relational-skeleton-intact partial schema matching (`M6`).

use super::{
    completion::{question_clauses, CompletionEvidenceParts},
    Completion, CompletionAlignment, CompletionEvidence, CompletionGrade, CompletionRoute, ConceptId, ConceptKind, ConceptMap, Pangine, ProjectionAssignment,
    QuestionSource,
};
use crate::Relevance;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

/// Step budget per connected MCS alignment call.
const PARTIAL_STEP_BUDGET: usize = 8_192;
/// Two-part MDL description cost per premise clause (in bits).
const CLAUSE_MDL_BITS: f64 = 0.5;
/// Maximum pairwise seeds inspected per `(outcome, relation-domain)` bucket.
const MAX_PAIRS_PER_BUCKET: usize = 21;
/// Beam width for atomic connected clause generalization.
const GENERALIZATION_BEAM_WIDTH: usize = 3;
/// Maximum total extracted targets for non-functional (multi-occurrence) unary predicates.
const MAX_NONFUNCTIONAL_TARGETS: usize = 128;

/// The abstraction tier of an induced Concept schema.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SchemaTier {
    /// Entity variables (`<?e>`) and/or BIC-verified concrete exception
    /// entities with literal vocabulary relations.
    Level1,
    /// Entity variables (`<?e>`) and relation variables (`[?r]`) induced
    /// across disjoint relation domains.
    Level2,
}

/// Summary returned by [`Pangine::consolidate`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsolidationSummary {
    level1_schemas: usize,
    level2_schemas: usize,
    concrete_experiences: usize,
    output_groups: usize,
}

impl ConsolidationSummary {
    /// Returns the number of induced Level-1 schemas retained after BIC pruning.
    pub fn level1_schemas(&self) -> usize {
        self.level1_schemas
    }

    /// Returns the number of induced Level-2 cross-relation schemas retained after BIC pruning.
    pub fn level2_schemas(&self) -> usize {
        self.level2_schemas
    }

    /// Returns the number of distinct positive concrete experiences inspected.
    pub fn concrete_experiences(&self) -> usize {
        self.concrete_experiences
    }

    /// Returns the number of discovered output-clause groups consolidated.
    pub fn output_groups(&self) -> usize {
        self.output_groups
    }
}

/// Public read-only view of one consolidated Concept schema.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConceptSchemaView {
    concept: ConceptId,
    tier: SchemaTier,
    total_support: usize,
    outcome_support: BTreeMap<ConceptId, usize>,
}

impl ConceptSchemaView {
    /// Returns the ordinary variable-bearing Concept representing this schema.
    pub fn concept(&self) -> &ConceptId {
        &self.concept
    }

    /// Returns whether this is a Level-1 or Level-2 schema.
    pub fn tier(&self) -> SchemaTier {
        self.tier
    }

    /// Returns the total positive evidence weight supporting this schema.
    pub fn total_support(&self) -> usize {
        self.total_support
    }

    /// Returns the positive evidence weight per outcome supported by this schema.
    pub fn outcome_support(&self) -> &BTreeMap<ConceptId, usize> {
        &self.outcome_support
    }
}

/// Disposable schema index derived for one mutable Percept memory.
#[derive(Clone, Default)]
pub(super) struct MemorySchemas {
    pub(super) groups: BTreeMap<OutputSignature, TargetGroupSchemas>,
    pub(super) target_relations: Option<BTreeSet<String>>,
}

impl MemorySchemas {
    pub(super) fn views(&self) -> Vec<ConceptSchemaView> {
        let mut views = Vec::new();
        for group in self.groups.values() {
            for schema in group.level1.iter().chain(&group.level2) {
                views.push(schema.to_view());
            }
        }
        views
    }
}

#[derive(Clone)]
pub(super) struct TargetGroupSchemas {
    pub(super) level1: Vec<InducedSchema>,
    pub(super) level2: Vec<InducedSchema>,
    /// All concrete experiences in this output group for coarsest Witten-Bell backoff.
    pub(super) concrete_outcomes: Vec<(QuestionSource, ConceptId)>,
}

/// Structural signature of a queryable output clause such as `<e0>->[role]->{out}`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct OutputSignature {
    pub(super) width: usize,
    pub(super) out_pos: usize,
    pub(super) anchor_positions: Vec<usize>,
    pub(super) fixed_vocab: Vec<(usize, String)>,
    pub(super) entity_output: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum SchemaToken {
    EntityVar(usize),
    ConcreteEntity(String),
    VocabVar(usize),
    Vocab(String),
    Output,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum OutcomeKey {
    Vocab(String),
    EntityVar(usize),
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct SchemaSpec {
    premise: Vec<Vec<SchemaToken>>,
    output_clause: Vec<SchemaToken>,
    num_entity_vars: usize,
    num_rel_vars: usize,
    entity_output_var: Option<usize>,
}

struct SchemaQueryMatch {
    matched_rels: usize,
    matched_total: usize,
    entity_map: Vec<(McsAtom, McsAtom)>,
    rel_map: Vec<(McsAtom, McsAtom)>,
}

struct GroupContext<'a> {
    signature: &'a OutputSignature,
    concrete: &'a [ExtractedCase],
    global_prior: &'a BTreeMap<OutcomeKey, f64>,
    num_classes: usize,
    step_budget: usize,
}

type SchemaMatchMap = BTreeMap<QuestionSource, (ConceptId, CompletionGrade, Option<ConceptId>, Vec<CompletionAlignment>)>;

#[derive(Clone)]
struct SchemaSupportEntry {
    source: QuestionSource,
    weight: usize,
    /// Concrete case entity bound to each schema `EntityVar(var_idx)` during consolidation.
    var_entities: BTreeMap<usize, ConceptId>,
}

#[derive(Clone)]
pub(super) struct InducedSchema {
    tier: SchemaTier,
    concept: ConceptId,
    premise: Vec<Vec<SchemaToken>>,
    output_clause: Vec<SchemaToken>,
    num_entity_vars: usize,
    entity_output_var: Option<usize>,
    /// Supporting concrete experiences per canonical outcome key.
    support: BTreeMap<OutcomeKey, Vec<SchemaSupportEntry>>,
    /// Displayable outcome support map (outcome ConceptId -> total evidence weight).
    outcome_support: BTreeMap<ConceptId, usize>,
    total_support: usize,
    loo_centibits: u32,
}

impl InducedSchema {
    fn to_view(&self) -> ConceptSchemaView {
        ConceptSchemaView { concept: self.concept.clone(), tier: self.tier, total_support: self.total_support, outcome_support: self.outcome_support.clone() }
    }

    fn specificity(&self) -> usize {
        self.premise.len()
    }
}

/// Canonical string-keyed token used internally by the MCS solver so ordering
/// never depends on engine-local `ConceptId` allocation indices.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum McsAtom {
    Entity(String),
    EntityVar(usize),
    Vocab(String),
    VocabVar(usize),
}

impl McsAtom {
    fn is_entity_slot(&self) -> bool {
        matches!(self, Self::Entity(_) | Self::EntityVar(_))
    }

    fn is_var(&self) -> bool {
        matches!(self, Self::EntityVar(_) | Self::VocabVar(_))
    }
}

/// Parsed anchored multi-clause query specification for `M4` and `M6`.
pub(super) struct AnchoredQuery {
    pub(super) output_percept: ConceptId,
    pub(super) signature: OutputSignature,
    pub(super) anchor_entities: Vec<(String, ConceptId)>,
    pub(super) premise_clauses: Vec<Vec<McsAtom>>,
    pub(super) entity_by_key: BTreeMap<String, ConceptId>,
    pub(super) vocab_by_key: BTreeMap<String, ConceptId>,
}

pub(super) struct ExtractedCase {
    pub(super) source: QuestionSource,
    pub(super) weight: usize,
    pub(super) anchors: Vec<(String, ConceptId)>,
    pub(super) raw_output: ConceptId,
    pub(super) premise: Vec<Vec<McsAtom>>,
    pub(super) entity_by_key: BTreeMap<String, ConceptId>,
}

struct McsResult {
    matched_pairs: Vec<(usize, usize)>,
    entity_map: Vec<(McsAtom, McsAtom)>,
    rel_map: Vec<(McsAtom, McsAtom)>,
}

/// Matches `clauses_a` into `clauses_b` via connected Maximum Common Subgraph
/// anchored at `anchor_pairs` under strict 1-to-1 entity bijection.
///
/// - When `a_is_schema` is `true`, `McsAtom::Entity(name)` in `clauses_a`
///   represents a pinned concrete exception entity that must match literally,
///   whereas `McsAtom::EntityVar(_)` maps 1-to-1 to any entity slot in `clauses_b`.
/// - When `a_is_schema` is `false`, `McsAtom::Entity(_)` in `clauses_a` maps
///   1-to-1 to any `McsAtom::Entity(_)` in `clauses_b`.
/// - When `rel_bijection` is `true`, position 1 of binary entity-entity
///   3-tuples maps 1-to-1 across vocabulary/relation-variable atoms.
fn max_common_connected_subgraph(
    clauses_a: &[Vec<McsAtom>],
    clauses_b: &[Vec<McsAtom>],
    anchor_pairs: &[(McsAtom, McsAtom)],
    a_is_schema: bool,
    rel_bijection: bool,
    step_budget: usize,
) -> McsResult {
    let a_ents: Vec<Vec<(usize, &McsAtom)>> =
        clauses_a.iter().map(|clause| clause.iter().enumerate().filter(|(_, atom)| atom.is_entity_slot()).collect()).collect();
    let b_ents: Vec<Vec<(usize, &McsAtom)>> =
        clauses_b.iter().map(|clause| clause.iter().enumerate().filter(|(_, atom)| atom.is_entity_slot()).collect()).collect();

    let mut compat: Vec<Vec<usize>> = vec![Vec::new(); clauses_a.len()];
    for (ia, ca) in clauses_a.iter().enumerate() {
        let a_is_rel_edge = is_binary_rel_clause(ca);
        for (ib, cb) in clauses_b.iter().enumerate() {
            if ca.len() != cb.len() {
                continue;
            }
            let b_is_rel_edge = is_binary_rel_clause(cb);
            let mut ok = true;
            for pos in 0..ca.len() {
                let ea = ca[pos].is_entity_slot();
                let eb = cb[pos].is_entity_slot();
                if ea != eb {
                    ok = false;
                    break;
                }
                if ea {
                    if a_is_schema && !ca[pos].is_var() && ca[pos] != cb[pos] {
                        ok = false;
                        break;
                    }
                } else if rel_bijection && a_is_rel_edge && b_is_rel_edge && pos == 1 {
                    // Relation position maps 1-to-1 under Level-2 / relation bijection.
                } else if ca[pos] != cb[pos] {
                    ok = false;
                    break;
                }
            }
            if ok {
                compat[ia].push(ib);
            }
        }
    }

    type MatchDelta<'a> = (Vec<(&'a McsAtom, &'a McsAtom)>, Option<(&'a McsAtom, &'a McsAtom)>);

    struct Search<'a> {
        clauses_a: &'a [Vec<McsAtom>],
        clauses_b: &'a [Vec<McsAtom>],
        a_ents: &'a [Vec<(usize, &'a McsAtom)>],
        b_ents: &'a [Vec<(usize, &'a McsAtom)>],
        compat: &'a [Vec<usize>],
        rel_bijection: bool,
        step_budget: usize,
        used_a: Vec<bool>,
        used_b: Vec<bool>,
        a_to_b: BTreeMap<&'a McsAtom, &'a McsAtom>,
        b_to_a: BTreeMap<&'a McsAtom, &'a McsAtom>,
        rel_a_to_b: BTreeMap<&'a McsAtom, &'a McsAtom>,
        rel_b_to_a: BTreeMap<&'a McsAtom, &'a McsAtom>,
        current: Vec<(usize, usize)>,
        best_score: (usize, usize),
        best_pairs: Vec<(usize, usize)>,
        best_entity_map: Vec<(McsAtom, McsAtom)>,
        best_rel_map: Vec<(McsAtom, McsAtom)>,
        steps: usize,
    }

    impl<'a> Search<'a> {
        fn is_binary_edge(&self, ia: usize) -> bool {
            self.a_ents[ia].len() >= 2
        }

        fn score_current(&self) -> (usize, usize) {
            let rels = self.current.iter().filter(|&&(ia, _)| self.is_binary_edge(ia)).count();
            (rels, self.current.len())
        }

        fn dfs(&mut self) {
            let score = self.score_current();
            if score > self.best_score {
                self.best_score = score;
                self.best_pairs = self.current.clone();
                self.best_entity_map = self.a_to_b.iter().map(|(k, v)| ((*k).clone(), (*v).clone())).collect();
                self.best_rel_map = self.rel_a_to_b.iter().map(|(k, v)| ((*k).clone(), (*v).clone())).collect();
            }
            if self.steps >= self.step_budget {
                return;
            }
            self.steps += 1;

            let mut best_frontier: Option<(usize, Vec<usize>)> = None;
            let mut remaining_possible_rels = 0_usize;
            let mut remaining_possible_total = 0_usize;

            for ia in 0..self.clauses_a.len() {
                if self.used_a[ia] || self.compat[ia].is_empty() {
                    continue;
                }
                let touches_bound = self.a_ents[ia].iter().any(|&(_, ea)| self.a_to_b.contains_key(ea));
                if !touches_bound {
                    remaining_possible_total += 1;
                    if self.is_binary_edge(ia) {
                        remaining_possible_rels += 1;
                    }
                    continue;
                }

                let mut valid_bs = Vec::new();
                for &ib in &self.compat[ia] {
                    if !self.used_b[ib] && self.can_match(ia, ib) {
                        valid_bs.push(ib);
                    }
                }
                if valid_bs.is_empty() {
                    continue;
                }
                remaining_possible_total += 1;
                if self.is_binary_edge(ia) {
                    remaining_possible_rels += 1;
                }
                let is_better = match &best_frontier {
                    None => true,
                    Some((prev_ia, prev_bs)) => (!self.is_binary_edge(ia), valid_bs.len(), ia) < (!self.is_binary_edge(*prev_ia), prev_bs.len(), *prev_ia),
                };
                if is_better {
                    best_frontier = Some((ia, valid_bs));
                }
            }

            if (score.0 + remaining_possible_rels, score.1 + remaining_possible_total) <= self.best_score {
                return;
            }

            let Some((ia, valid_bs)) = best_frontier else {
                return;
            };

            self.used_a[ia] = true;
            for ib in valid_bs {
                if self.steps >= self.step_budget {
                    break;
                }
                let (added_ents, added_rel) = self.apply_match(ia, ib);
                self.used_b[ib] = true;
                self.current.push((ia, ib));
                self.dfs();
                self.current.pop();
                self.used_b[ib] = false;
                self.undo_match(&added_ents, added_rel);
            }

            let skip_rels = remaining_possible_rels.saturating_sub(usize::from(self.is_binary_edge(ia)));
            let skip_total = remaining_possible_total.saturating_sub(1);
            if (score.0 + skip_rels, score.1 + skip_total) > self.best_score && self.steps < self.step_budget {
                self.dfs();
            }
            self.used_a[ia] = false;
        }

        fn can_match(&self, ia: usize, ib: usize) -> bool {
            let mut local_a_to_b: Vec<(&McsAtom, &McsAtom)> = Vec::new();
            for (&(_, ea), &(_, eb)) in self.a_ents[ia].iter().zip(self.b_ents[ib].iter()) {
                if let Some(&mapped_b) = self.a_to_b.get(ea) {
                    if mapped_b != eb {
                        return false;
                    }
                } else if let Some(&mapped_a) = self.b_to_a.get(eb) {
                    if mapped_a != ea {
                        return false;
                    }
                }
                if local_a_to_b.iter().any(|&(la, lb)| (la == ea) != (lb == eb)) {
                    return false;
                }
                local_a_to_b.push((ea, eb));
            }
            if self.rel_bijection && is_binary_rel_clause(&self.clauses_a[ia]) {
                let ra = &self.clauses_a[ia][1];
                let rb = &self.clauses_b[ib][1];
                if let Some(&mb) = self.rel_a_to_b.get(ra) {
                    if mb != rb {
                        return false;
                    }
                } else if let Some(&ma) = self.rel_b_to_a.get(rb) {
                    if ma != ra {
                        return false;
                    }
                }
            }
            true
        }

        fn apply_match(&mut self, ia: usize, ib: usize) -> MatchDelta<'a> {
            let mut added_ents = Vec::new();
            for (&(_, ea), &(_, eb)) in self.a_ents[ia].iter().zip(self.b_ents[ib].iter()) {
                if !self.a_to_b.contains_key(ea) {
                    self.a_to_b.insert(ea, eb);
                    self.b_to_a.insert(eb, ea);
                    added_ents.push((ea, eb));
                }
            }
            let mut added_rel = None;
            if self.rel_bijection && is_binary_rel_clause(&self.clauses_a[ia]) {
                let ra = &self.clauses_a[ia][1];
                let rb = &self.clauses_b[ib][1];
                if !self.rel_a_to_b.contains_key(ra) {
                    self.rel_a_to_b.insert(ra, rb);
                    self.rel_b_to_a.insert(rb, ra);
                    added_rel = Some((ra, rb));
                }
            }
            (added_ents, added_rel)
        }

        fn undo_match(&mut self, added_ents: &[(&'a McsAtom, &'a McsAtom)], added_rel: Option<(&'a McsAtom, &'a McsAtom)>) {
            for &(ea, eb) in added_ents {
                self.a_to_b.remove(ea);
                self.b_to_a.remove(eb);
            }
            if let Some((ra, rb)) = added_rel {
                self.rel_a_to_b.remove(ra);
                self.rel_b_to_a.remove(rb);
            }
        }
    }

    let mut a_to_b = BTreeMap::new();
    let mut b_to_a = BTreeMap::new();
    for (anchor_a, anchor_b) in anchor_pairs {
        if a_is_schema && !anchor_a.is_var() && anchor_a != anchor_b {
            return McsResult { matched_pairs: Vec::new(), entity_map: Vec::new(), rel_map: Vec::new() };
        }
        if let Some(&prev) = a_to_b.get(anchor_a) {
            if prev != anchor_b {
                return McsResult { matched_pairs: Vec::new(), entity_map: Vec::new(), rel_map: Vec::new() };
            }
        } else if let Some(&prev) = b_to_a.get(anchor_b) {
            if prev != anchor_a {
                return McsResult { matched_pairs: Vec::new(), entity_map: Vec::new(), rel_map: Vec::new() };
            }
        } else {
            a_to_b.insert(anchor_a, anchor_b);
            b_to_a.insert(anchor_b, anchor_a);
        }
    }

    let initial_entity_map = a_to_b.iter().map(|(k, v)| ((*k).clone(), (*v).clone())).collect();
    let mut search = Search {
        clauses_a,
        clauses_b,
        a_ents: &a_ents,
        b_ents: &b_ents,
        compat: &compat,
        rel_bijection,
        step_budget,
        used_a: vec![false; clauses_a.len()],
        used_b: vec![false; clauses_b.len()],
        a_to_b,
        b_to_a,
        rel_a_to_b: BTreeMap::new(),
        rel_b_to_a: BTreeMap::new(),
        current: Vec::new(),
        best_score: (0, 0),
        best_pairs: Vec::new(),
        best_entity_map: initial_entity_map,
        best_rel_map: Vec::new(),
        steps: 0,
    };
    search.dfs();

    McsResult { matched_pairs: search.best_pairs, entity_map: search.best_entity_map, rel_map: search.best_rel_map }
}

pub(super) fn is_binary_rel_clause(clause: &[McsAtom]) -> bool {
    clause.len() == 3 && clause[0].is_entity_slot() && !clause[1].is_entity_slot() && clause[2].is_entity_slot()
}

fn is_binary_schema_clause(clause: &[SchemaToken]) -> bool {
    clause.len() == 3
        && matches!(clause[0], SchemaToken::EntityVar(_) | SchemaToken::ConcreteEntity(_))
        && matches!(clause[1], SchemaToken::Vocab(_) | SchemaToken::VocabVar(_))
        && matches!(clause[2], SchemaToken::EntityVar(_) | SchemaToken::ConcreteEntity(_))
}

// Public consolidation API and query-time M4 / M6 matchers.
impl Pangine {
    /// Explicitly induces and caches Level-1 and Level-2 Concept schemas for
    /// a mutable Percept memory, returning a summary of the retained schemas.
    ///
    /// Concrete experiences and their evidence counts are never mutated. Any
    /// later mutation to `percept` clears the derived schema index so stale
    /// support counts are never returned.
    pub fn consolidate(&mut self, percept: &ConceptId) -> Option<ConsolidationSummary> {
        self.consolidate_inner(percept, None)
    }

    /// Explicitly induces and caches Level-1 and Level-2 Concept schemas for
    /// `percept`, restricted to output clauses whose relation vocabulary
    /// matches one of `target_relations`.
    ///
    /// Scoping consolidation to the target relation(s) avoids wasting work on
    /// high-fanout structural relations (such as `[has]`, `[el]`, or graph
    /// edges) in large relational experiences. Returns `None` if `percept` is
    /// not mutable, `target_relations` is empty, or any target is not an owned
    /// named vocabulary Concept.
    pub fn consolidate_relations(&mut self, percept: &ConceptId, target_relations: &[ConceptId]) -> Option<ConsolidationSummary> {
        let target_names = self.validate_target_relations(target_relations)?;
        self.consolidate_inner(percept, Some(target_names))
    }

    pub(super) fn validate_target_relations(&self, target_relations: &[ConceptId]) -> Option<BTreeSet<String>> {
        if target_relations.is_empty() {
            return None;
        }
        let mut names = BTreeSet::new();
        for relation in target_relations {
            let name = self.get_name(relation)?;
            names.insert(name.to_owned());
        }
        Some(names)
    }

    pub(super) fn consolidate_with_relation_names(&mut self, percept: &ConceptId, target_names: Option<BTreeSet<String>>) -> Option<ConsolidationSummary> {
        self.consolidate_inner(percept, target_names)
    }

    fn consolidate_inner(&mut self, percept: &ConceptId, target_names: Option<BTreeSet<String>>) -> Option<ConsolidationSummary> {
        if !self.is_mutable_percept(percept) {
            return None;
        }
        let ordered_sources = self.canonical_consolidation_sources(percept, true);
        let concrete_experiences = ordered_sources.len();

        let signatures = self.discover_target_signatures(&ordered_sources, target_names.as_ref());
        let mut memory_schemas = MemorySchemas { groups: BTreeMap::new(), target_relations: target_names };
        let mut level1_total = 0_usize;
        let mut level2_total = 0_usize;

        for signature in signatures {
            let group = self.induce_target_group(&signature, &ordered_sources);
            if !group.level1.is_empty() || !group.level2.is_empty() {
                level1_total += group.level1.len();
                level2_total += group.level2.len();
                memory_schemas.groups.insert(signature, group);
            }
        }

        let output_groups = memory_schemas.groups.len();
        if output_groups == 0 {
            self.percept_schemas.remove(&percept.index());
        } else {
            self.percept_schemas.insert(percept.index(), memory_schemas);
        }

        Some(ConsolidationSummary { level1_schemas: level1_total, level2_schemas: level2_total, concrete_experiences, output_groups })
    }

    pub(super) fn canonical_consolidation_sources(&self, percept: &ConceptId, include_bipolar_strength: bool) -> Vec<(String, QuestionSource, usize)> {
        let entries = self.question_source_entries(percept).unwrap_or_default();
        // Order experiences canonically by spelling so induction is invariant
        // to allocation order and partition routing.
        let mut ordered_sources: Vec<(String, QuestionSource, usize)> = entries
            .into_iter()
            .filter_map(|(concept, (relevance, evidence))| {
                let count = usize::try_from(relevance.count()).ok().filter(|&count| count > 0).or_else(|| {
                    if include_bipolar_strength && evidence.has_negative() {
                        usize::try_from(evidence.strength()).ok().filter(|&strength| strength > 0)
                    } else {
                        None
                    }
                })?;
                let spelling = self.format_concept(&concept, false);
                Some((spelling, QuestionSource::from_percept_with_evidence(percept.clone(), concept, relevance, evidence), count))
            })
            .collect();
        ordered_sources.sort_by(|left, right| left.0.cmp(&right.0));
        ordered_sources
    }

    /// Returns the currently consolidated Level-1 and Level-2 schemas for an
    /// owned Percept (including Pass-3 motif schemas when hierarchically
    /// consolidated), or an empty vector when unconsolidated.
    pub fn schemas(&self, percept: &ConceptId) -> Vec<ConceptSchemaView> {
        if !self.is_mutable_percept(percept) {
            return Vec::new();
        }
        let mut views = self.percept_schemas.get(&percept.index()).map_or_else(Vec::new, MemorySchemas::views);
        if let Some(hierarchical) = self.percept_hierarchical.get(&percept.index()) {
            views.extend(hierarchical.schema_views());
        }
        views
    }

    /// Drops any derived schemas and hierarchical motif chunk indexes cached
    /// for `percept` without changing its remembered concrete experiences.
    pub fn clear_schemas(&mut self, percept: &ConceptId) -> bool {
        if !self.is_mutable_percept(percept) {
            return false;
        }
        let cleared_flat = self.percept_schemas.remove(&percept.index()).is_some();
        let cleared_hier = self.percept_hierarchical.remove(&percept.index()).is_some();
        cleared_flat || cleared_hier
    }

    /// Extracts an anchored multi-clause entity query specification when
    /// `question` is an unordered conjunction of `>= 2` ordered clauses with a
    /// single output clause containing one output Percept and at least one
    /// concrete `Entity` anchor.
    pub(super) fn extract_anchored_query(&self, question: &ConceptId) -> Option<AnchoredQuery> {
        let clauses = question_clauses(question);
        if clauses.len() < 2 {
            return None;
        }

        let mut output_clause_index = None;
        let mut output_percept = None;
        let mut output_pos = 0;

        for (index, clause) in clauses.iter().enumerate() {
            let components = clause.0.ordered_components()?;
            let mut clause_percepts = 0;
            for (pos, component) in components.iter().enumerate() {
                if self.is_percept(component) {
                    clause_percepts += 1;
                    if output_clause_index.is_some() || clause_percepts > 1 {
                        return None;
                    }
                    output_clause_index = Some(index);
                    output_percept = Some(component.clone());
                    output_pos = pos;
                } else if !matches!(component.0.kind, ConceptKind::Entity(_) | ConceptKind::Named(_)) {
                    return None;
                }
            }
        }

        let out_idx = output_clause_index?;
        let output_percept = output_percept?;
        let out_components = clauses[out_idx].0.ordered_components()?;
        let mut anchor_positions = Vec::new();
        let mut anchor_entities = Vec::new();
        let mut fixed_vocab = Vec::new();
        let mut entity_by_key = BTreeMap::new();
        let mut vocab_by_key = BTreeMap::new();

        for (pos, component) in out_components.iter().enumerate() {
            if pos == output_pos {
                continue;
            }
            match &component.0.kind {
                ConceptKind::Entity(name) => {
                    anchor_positions.push(pos);
                    anchor_entities.push((name.clone(), component.clone()));
                    entity_by_key.insert(name.clone(), component.clone());
                }
                ConceptKind::Named(name) => {
                    fixed_vocab.push((pos, name.clone()));
                    vocab_by_key.insert(name.clone(), component.clone());
                }
                _ => return None,
            }
        }
        if anchor_positions.is_empty() {
            return None;
        }

        let mut premise_clauses = Vec::with_capacity(clauses.len() - 1);
        for (index, clause) in clauses.iter().enumerate() {
            if index == out_idx {
                continue;
            }
            let components = clause.0.ordered_components()?;
            let mut atoms = Vec::with_capacity(components.len());
            for component in components {
                match &component.0.kind {
                    ConceptKind::Entity(name) => {
                        entity_by_key.insert(name.clone(), component.clone());
                        atoms.push(McsAtom::Entity(name.clone()));
                    }
                    ConceptKind::Named(name) => {
                        vocab_by_key.insert(name.clone(), component.clone());
                        atoms.push(McsAtom::Vocab(name.clone()));
                    }
                    _ => return None,
                }
            }
            premise_clauses.push(atoms);
        }
        premise_clauses.sort();

        Some(AnchoredQuery {
            output_percept,
            signature: OutputSignature {
                width: out_components.len(),
                out_pos: output_pos,
                anchor_positions,
                fixed_vocab,
                // Signature lookup checks both vocab-output and entity-output groups.
                entity_output: false,
            },
            anchor_entities,
            premise_clauses,
            entity_by_key,
            vocab_by_key,
        })
    }

    pub(super) fn partial_step_budget(&self) -> usize {
        self.generalization_step_budget.clamp(1, PARTIAL_STEP_BUDGET)
    }

    /// Runs `M4` (connected partial structure mapping anchored at the queried
    /// output entity) over the supplied concrete sources.
    pub(super) fn partial_entity_completions(&mut self, query: &AnchoredQuery, question: &ConceptId, sources: &[QuestionSource]) -> Vec<Completion> {
        let pairs = sources.iter().map(|source| (source.concept.clone(), source.clone())).collect::<Vec<_>>();
        self.partial_entity_completions_from_pairs(query, question, &pairs, true)
    }

    /// Runs `M4` over `(graph_concept, original_source)` pairs, allowing
    /// hierarchically re-expressed motif graphs to match quickly while
    /// tethering every emitted completion to its original concrete source.
    pub(super) fn partial_entity_completions_from_pairs(
        &mut self,
        query: &AnchoredQuery,
        question: &ConceptId,
        pairs: &[(ConceptId, QuestionSource)],
        include_bipolar_strength: bool,
    ) -> Vec<Completion> {
        let total_q_rels = query.premise_clauses.iter().filter(|clause| is_binary_rel_clause(clause)).count();
        let total_q_clauses = query.premise_clauses.len();
        let step_budget = self.partial_step_budget();

        let mut completions = Vec::new();
        for (graph_concept, source) in pairs {
            let weight = usize::try_from(source.relevance.count()).ok().filter(|&count| count > 0).or_else(|| {
                if include_bipolar_strength && source.evidence.has_negative() {
                    usize::try_from(source.evidence.strength()).ok().filter(|&strength| strength > 0)
                } else {
                    None
                }
            });
            let Some(weight) = weight else {
                continue;
            };
            let extracted = self.extract_cases_from_concept(graph_concept, source, weight, &query.signature);
            if extracted.is_empty() {
                continue;
            }

            // Track best match for this single experience across its candidate output clauses.
            type SourceBest = (CompletionGrade, Vec<(ConceptId, Vec<CompletionAlignment>)>);
            let mut best_for_source: Option<SourceBest> = None;
            let mut found_exact = false;

            for case in extracted {
                let anchor_pairs = query
                    .anchor_entities
                    .iter()
                    .zip(case.anchors.iter())
                    .map(|((qa, _), (ca, _))| (McsAtom::Entity(qa.clone()), McsAtom::Entity(ca.clone())))
                    .collect::<Vec<_>>();
                let mcs = max_common_connected_subgraph(&query.premise_clauses, &case.premise, &anchor_pairs, false, false, step_budget);
                let matched_total = mcs.matched_pairs.len();
                if matched_total == 0 {
                    continue;
                }
                let matched_rels = mcs.matched_pairs.iter().filter(|&&(ia, _)| is_binary_rel_clause(&query.premise_clauses[ia])).count();
                let unmatched_rels = total_q_rels.saturating_sub(matched_rels);
                let unmatched_clauses = total_q_clauses.saturating_sub(matched_total);

                let any_entity_differed = mcs.entity_map.iter().any(|(left, right)| left != right);
                if unmatched_rels == 0 && unmatched_clauses == 0 && !any_entity_differed {
                    found_exact = true;
                    break;
                }

                let grade = if unmatched_rels == 0 && unmatched_clauses == 0 {
                    CompletionGrade::Generalized { distance: 0 }
                } else {
                    CompletionGrade::ConcretePartial { unmatched_rels, unmatched_clauses }
                };

                let mut reverse_map = BTreeMap::new();
                let mut alignments = Vec::new();
                for (q_atom, c_atom) in &mcs.entity_map {
                    if let (McsAtom::Entity(q_key), McsAtom::Entity(c_key)) = (q_atom, c_atom) {
                        if let (Some(q_id), Some(c_id)) = (query.entity_by_key.get(q_key), case.entity_by_key.get(c_key)) {
                            if q_id != c_id {
                                reverse_map.insert(c_id.clone(), q_id.clone());
                                alignments.push(CompletionAlignment::new(q_id.clone(), c_id.clone()));
                            }
                        }
                    }
                }
                let output_value = self.respecialize_concept(&case.raw_output, &reverse_map);
                match &mut best_for_source {
                    Some((best_grade, rows)) if grade == *best_grade => rows.push((output_value, alignments)),
                    Some((best_grade, _)) if grade > *best_grade => {}
                    _ => best_for_source = Some((grade, vec![(output_value, alignments)])),
                }
            }

            if found_exact {
                continue;
            }
            let Some((grade, rows)) = best_for_source else {
                continue;
            };
            for (output_value, alignments) in rows {
                completions.push(build_source_completion(question, &query.output_percept, output_value, source, grade, alignments, None));
            }
        }
        completions
    }

    /// Runs `M6` (relational-skeleton-intact partial schema matching) across
    /// consolidated schemas of `percepts`. Returns `Some((completions, covered_percepts))`
    /// where `covered_percepts` are the Percepts fully covered by an exact-fit
    /// Level-1 schema (`unmatched_rels == 0 && unmatched_clauses == 0`, so no
    /// concrete `M4` match can outrank it). Percepts with only partial or
    /// lower-coverage schema matches still emit their schema completions but
    /// stay uncovered so `M4` can compete on specificity and deduplicate per source.
    pub(super) fn schema_completions(
        &mut self,
        percepts: &[ConceptId],
        question: &ConceptId,
        exact_sources: &BTreeSet<QuestionSource>,
    ) -> Option<(Vec<Completion>, BTreeSet<ConceptId>)> {
        let query = self.extract_anchored_query(question)?;
        let total_q_rels = query.premise_clauses.iter().filter(|clause| is_binary_rel_clause(clause)).count();
        let step_budget = self.partial_step_budget();
        let mut covered_percepts = BTreeSet::new();
        let mut completions = Vec::new();

        for percept in percepts {
            let Some(memory_schemas) = self.percept_schemas.get(&percept.index()).cloned() else {
                continue;
            };
            let (percept_rows, exact_full_l1) = self.match_memory_schemas_to_query(&memory_schemas, &query, question, exact_sources, total_q_rels, step_budget);
            if exact_full_l1 {
                covered_percepts.insert(percept.clone());
            }
            completions.extend(percept_rows);
        }

        Some((completions, covered_percepts))
    }

    pub(super) fn match_memory_schemas_to_query(
        &mut self,
        memory_schemas: &MemorySchemas,
        query: &AnchoredQuery,
        question: &ConceptId,
        exact_sources: &BTreeSet<QuestionSource>,
        total_q_rels: usize,
        step_budget: usize,
    ) -> (Vec<Completion>, bool) {
        // A query signature can match a vocab-output group, an entity-output group, or both.
        let mut matching_groups = Vec::new();
        for entity_output in [false, true] {
            let mut sig = query.signature.clone();
            sig.entity_output = entity_output;
            if let Some(group) = memory_schemas.groups.get(&sig) {
                matching_groups.push((entity_output, group));
            }
        }
        if matching_groups.is_empty() {
            return (Vec::new(), false);
        }

        // Deduplicate every concrete experience to its single finest matched grade.
        let mut best_by_source = SchemaMatchMap::new();
        let mut matched_any = false;
        let mut exact_full_l1 = false;

        for &(entity_output, group) in &matching_groups {
            for (schemas, tier, rel_bijection) in [(&group.level1, SchemaTier::Level1, false), (&group.level2, SchemaTier::Level2, true)] {
                for schema in schemas {
                    let Some(SchemaQueryMatch { matched_rels, matched_total, entity_map, rel_map }) =
                        self.match_schema_to_query(schema, query, rel_bijection, step_budget)
                    else {
                        continue;
                    };
                    let unmatched_rels = total_q_rels.saturating_sub(matched_rels);
                    let unmatched_clauses = schema.premise.len().saturating_sub(matched_total);
                    let is_exact_full_l1 = tier == SchemaTier::Level1 && unmatched_rels == 0 && unmatched_clauses == 0;
                    let grade = match tier {
                        SchemaTier::Level1 => CompletionGrade::SchemaL1 {
                            unmatched_rels,
                            matched_rels,
                            unmatched_clauses,
                            matched_clauses: matched_total,
                            support: schema.total_support,
                        },
                        SchemaTier::Level2 => CompletionGrade::SchemaL2 {
                            unmatched_rels,
                            matched_rels,
                            unmatched_clauses,
                            matched_clauses: matched_total,
                            support: schema.total_support,
                        },
                    };

                    // Map schema entity variables to query entities and record Level-2
                    // relation-variable alignments (`[q_rel] ~ [?rk]`). Concrete per-source
                    // entity alignments (`<q_ent> ~ <case_ent>`) are resolved below per
                    // supporting experience so `R2` continuation stays context-aware after
                    // consolidation.
                    let mut var_to_query_entity = BTreeMap::<usize, ConceptId>::new();
                    for (schema_atom, query_atom) in &entity_map {
                        if let (McsAtom::EntityVar(var_idx), McsAtom::Entity(q_name)) = (schema_atom, query_atom) {
                            if let Some(q_id) = query.entity_by_key.get(q_name) {
                                var_to_query_entity.insert(*var_idx, q_id.clone());
                            }
                        }
                    }
                    let mut rel_alignments = Vec::new();
                    for (schema_atom, query_atom) in &rel_map {
                        if let (McsAtom::VocabVar(rel_idx), McsAtom::Vocab(q_name)) = (schema_atom, query_atom) {
                            if let Some(q_id) = query.vocab_by_key.get(q_name) {
                                let var_id = self.reference_vocab_var(&format!("r{rel_idx}"));
                                rel_alignments.push(CompletionAlignment::new(q_id.clone(), var_id));
                            }
                        }
                    }

                    if let Some(out_var) = schema.entity_output_var {
                        let Some(resolved_entity) = var_to_query_entity.get(&out_var).cloned() else {
                            continue;
                        };
                        matched_any = true;
                        exact_full_l1 |= is_exact_full_l1;
                        for sources in schema.support.values() {
                            for entry in sources {
                                if exact_sources.contains(&entry.source) {
                                    continue;
                                }
                                let alignments = self.schema_source_alignments(&var_to_query_entity, &entry.var_entities, &rel_alignments);
                                record_finest_schema_match(
                                    &mut best_by_source,
                                    entry.source.clone(),
                                    resolved_entity.clone(),
                                    grade,
                                    Some(schema.concept.clone()),
                                    alignments,
                                );
                            }
                        }
                    } else if !entity_output {
                        matched_any = true;
                        exact_full_l1 |= is_exact_full_l1;
                        for (outcome_key, sources) in &schema.support {
                            let OutcomeKey::Vocab(label_name) = outcome_key else {
                                continue;
                            };
                            let outcome_id = self.reference_name(label_name);
                            for entry in sources {
                                if exact_sources.contains(&entry.source) {
                                    continue;
                                }
                                let alignments = self.schema_source_alignments(&var_to_query_entity, &entry.var_entities, &rel_alignments);
                                record_finest_schema_match(
                                    &mut best_by_source,
                                    entry.source.clone(),
                                    outcome_id.clone(),
                                    grade,
                                    Some(schema.concept.clone()),
                                    alignments,
                                );
                            }
                        }
                    }
                }
            }
        }

        if !matched_any {
            return (Vec::new(), false);
        }

        // Coarsest global backoff over concrete vocabulary-label outcomes not
        // already covered by an Exact or finer schema derivation.
        for &(entity_output, group) in &matching_groups {
            if entity_output {
                continue;
            }
            for (source, outcome) in &group.concrete_outcomes {
                if !exact_sources.contains(source) && !best_by_source.contains_key(source) {
                    record_finest_schema_match(&mut best_by_source, source.clone(), outcome.clone(), CompletionGrade::GlobalBackoff, None, Vec::new());
                }
            }
        }

        let completions = best_by_source
            .into_iter()
            .map(|(source, (output_value, grade, schema_concept, alignments))| {
                build_source_completion(question, &query.output_percept, output_value, &source, grade, alignments, schema_concept)
            })
            .collect();
        (completions, exact_full_l1)
    }

    /// Checks whether `schema`'s relational skeleton embeds intact into `query`
    /// under `M6` (allowing unary attributes to match partially).
    fn match_schema_to_query(&self, schema: &InducedSchema, query: &AnchoredQuery, rel_bijection: bool, step_budget: usize) -> Option<SchemaQueryMatch> {
        let schema_clauses = schema_premise_to_mcs_atoms(&schema.premise);
        let schema_rels = schema_clauses.iter().filter(|clause| is_binary_rel_clause(clause)).count();

        let anchor_pairs = query
            .signature
            .anchor_positions
            .iter()
            .zip(query.anchor_entities.iter())
            .filter_map(|(&pos, (q_name, _))| {
                let s_atom = schema_token_to_mcs_atom(schema.output_clause.get(pos)?)?;
                Some((s_atom, McsAtom::Entity(q_name.clone())))
            })
            .collect::<Vec<_>>();
        if anchor_pairs.len() != query.anchor_entities.len() {
            return None;
        }

        let mcs = max_common_connected_subgraph(&schema_clauses, &query.premise_clauses, &anchor_pairs, true, rel_bijection, step_budget);
        let matched_total = mcs.matched_pairs.len();
        if matched_total == 0 {
            return None;
        }
        let matched_rels = mcs.matched_pairs.iter().filter(|&&(ia, _)| is_binary_rel_clause(&schema_clauses[ia])).count();
        // Intact relational skeleton invariant (`M6`): every binary edge in the
        // schema must embed injectively while unary attributes degrade smoothly.
        if matched_rels < schema_rels {
            return None;
        }
        Some(SchemaQueryMatch { matched_rels, matched_total, entity_map: mcs.entity_map, rel_map: mcs.rel_map })
    }

    pub(super) fn discover_target_signatures(
        &self,
        sources: &[(String, QuestionSource, usize)],
        target_relations: Option<&BTreeSet<String>>,
    ) -> Vec<OutputSignature> {
        let all = self.discover_output_signatures(sources);
        match target_relations {
            None => all,
            Some(targets) => all.into_iter().filter(|sig| sig.fixed_vocab.iter().any(|(_, vocab)| targets.contains(vocab))).collect(),
        }
    }

    fn discover_output_signatures(&self, sources: &[(String, QuestionSource, usize)]) -> Vec<OutputSignature> {
        // Track `(distinct_experiences, max_per_experience, total_instances)` per candidate signature.
        let mut stats = BTreeMap::<OutputSignature, (usize, usize, usize)>::new();
        for (_, source, _) in sources {
            let Some(clauses) = self.extract_ordered_clauses(&source.concept) else {
                continue;
            };
            if clauses.len() < 2 {
                continue;
            }
            // Pre-collect entities appearing in each clause to detect functional entity outputs.
            let clause_entities: Vec<BTreeSet<&str>> = clauses
                .iter()
                .map(|components| {
                    components
                        .iter()
                        .filter_map(|component| match &component.0.kind {
                            ConceptKind::Entity(name) => Some(name.as_str()),
                            _ => None,
                        })
                        .collect()
                })
                .collect();

            let mut per_experience = BTreeMap::<OutputSignature, usize>::new();
            for (idx, components) in clauses.iter().enumerate() {
                if components.len() < 2 {
                    continue;
                }
                if !components.iter().all(|c| matches!(c.0.kind, ConceptKind::Entity(_) | ConceptKind::Named(_))) {
                    continue;
                }
                let out_pos = components.len() - 1;
                let (entity_output, out_entity_name) = match &components[out_pos].0.kind {
                    ConceptKind::Named(_) => (false, None),
                    ConceptKind::Entity(name) => (true, Some(name.as_str())),
                    _ => continue,
                };
                if let Some(out_name) = out_entity_name {
                    // For entity-valued outputs (e.g. `<Tom>->[grandparent]-><Ann>`),
                    // require the output entity to appear in at least one premise clause.
                    let in_premise = clause_entities.iter().enumerate().any(|(other, ents)| other != idx && ents.contains(out_name));
                    if !in_premise {
                        continue;
                    }
                }
                let mut anchor_positions = Vec::new();
                let mut fixed_vocab = Vec::new();
                for (pos, component) in components.iter().enumerate() {
                    if pos == out_pos {
                        continue;
                    }
                    match &component.0.kind {
                        ConceptKind::Entity(_) => anchor_positions.push(pos),
                        ConceptKind::Named(name) => fixed_vocab.push((pos, name.clone())),
                        _ => {}
                    }
                }
                if anchor_positions.is_empty() || fixed_vocab.is_empty() {
                    continue;
                }
                let signature = OutputSignature { width: components.len(), out_pos, anchor_positions, fixed_vocab, entity_output };
                *per_experience.entry(signature).or_insert(0) += 1;
            }

            for (signature, count_in_exp) in per_experience {
                let entry = stats.entry(signature).or_insert((0, 0, 0));
                entry.0 += 1;
                entry.1 = entry.1.max(count_in_exp);
                entry.2 += count_in_exp;
            }
        }

        stats
            .into_iter()
            .filter_map(|(signature, (distinct_exps, max_per_exp, total_instances))| {
                if distinct_exps < 2 {
                    return None;
                }
                if max_per_exp == 1 {
                    return Some(signature);
                }
                if !signature.entity_output && total_instances <= MAX_NONFUNCTIONAL_TARGETS {
                    return Some(signature);
                }
                None
            })
            .collect()
    }

    fn induce_target_group(&mut self, signature: &OutputSignature, sources: &[(String, QuestionSource, usize)]) -> TargetGroupSchemas {
        let mut concrete = Vec::new();
        for (_, source, weight) in sources {
            for case in self.extract_cases_for_signature(source, *weight, signature) {
                concrete.push(case);
            }
        }
        self.induce_target_group_from_cases(signature, concrete)
    }

    pub(super) fn induce_target_group_from_cases(&mut self, signature: &OutputSignature, concrete: Vec<ExtractedCase>) -> TargetGroupSchemas {
        let concrete_outcomes: Vec<(QuestionSource, ConceptId)> = concrete.iter().map(|case| (case.source.clone(), case.raw_output.clone())).collect();
        if concrete.is_empty() {
            return TargetGroupSchemas { level1: Vec::new(), level2: Vec::new(), concrete_outcomes };
        }

        // Empirical global prior over outcome keys weighted by experience Relevance.
        let mut global_counts = BTreeMap::<OutcomeKey, usize>::new();
        for case in &concrete {
            let key = case_outcome_key(case, signature);
            *global_counts.entry(key).or_insert(0) += case.weight;
        }
        let num_classes = global_counts.len().max(1);
        let total_weight: usize = global_counts.values().sum();
        let global_prior: BTreeMap<OutcomeKey, f64> =
            global_counts.iter().map(|(k, &c)| (k.clone(), (c as f64 + 1.0) / (total_weight as f64 + num_classes as f64))).collect();

        // Partition experiences into connected components of binary-edge relation overlap.
        let case_rels: Vec<BTreeSet<String>> = concrete.iter().map(|case| case_relation_vocab(&case.premise)).collect();
        let domain_ids = relation_domain_components(&case_rels);

        // Level-1 seeding: pairwise connected MCS within each `(outcome_key, domain)` bucket.
        let mut by_bucket = BTreeMap::<(OutcomeKey, usize), Vec<usize>>::new();
        for (idx, case) in concrete.iter().enumerate() {
            by_bucket.entry((case_outcome_key(case, signature), domain_ids[idx])).or_default().push(idx);
        }

        let step_budget = self.partial_step_budget();
        let ctx = GroupContext { signature, concrete: &concrete, global_prior: &global_prior, num_classes, step_budget };
        let mut seed_l1 = BTreeSet::<SchemaSpec>::new();
        for indices in by_bucket.values() {
            if indices.len() == 1 && concrete[indices[0]].weight >= 2 {
                // Repeated single concrete experience (e.g. x5(...)): self-abstract into a seed.
                let case = &concrete[indices[0]];
                let all_pairs: Vec<(usize, usize)> = (0..case.premise.len()).map(|i| (i, i)).collect();
                if let Some(seed) = canonicalize_schema_from_case(case, signature, &all_pairs) {
                    if !seed.premise.is_empty() {
                        seed_l1.insert(seed);
                    }
                }
                continue;
            }
            let mut tried = 0_usize;
            for i in 0..indices.len() {
                for j in (i + 1)..indices.len() {
                    if tried >= MAX_PAIRS_PER_BUCKET {
                        break;
                    }
                    tried += 1;
                    let a = &concrete[indices[i]];
                    let b = &concrete[indices[j]];
                    let anchor_pairs = a
                        .anchors
                        .iter()
                        .zip(b.anchors.iter())
                        .map(|((aa, _), (ba, _))| (McsAtom::Entity(aa.clone()), McsAtom::Entity(ba.clone())))
                        .collect::<Vec<_>>();
                    let mcs = max_common_connected_subgraph(&a.premise, &b.premise, &anchor_pairs, false, false, step_budget);
                    if mcs.matched_pairs.is_empty() {
                        continue;
                    }
                    if let Some(seed) = canonicalize_schema_from_case(a, signature, &mcs.matched_pairs) {
                        if !seed.premise.is_empty() {
                            seed_l1.insert(seed);
                        }
                    }
                }
            }
        }

        // Memoized beam-3 atomic connected BIC generalization.
        let mut cache_l1 = BTreeMap::<(Vec<Vec<SchemaToken>>, Vec<SchemaToken>), InducedSchema>::new();
        let mut optima_l1 = BTreeMap::<(Vec<Vec<SchemaToken>>, Vec<SchemaToken>), InducedSchema>::new();
        let mut expanded = BTreeSet::<(Vec<Vec<SchemaToken>>, Vec<SchemaToken>)>::new();
        let mut queue = Vec::new();

        for spec in seed_l1 {
            let key = (spec.premise.clone(), spec.output_clause.clone());
            let schema = cache_l1.entry(key.clone()).or_insert_with(|| self.score_candidate_schema(SchemaTier::Level1, spec, &ctx)).clone();
            if num_classes <= 1 {
                if schema.total_support >= 2 {
                    optima_l1.insert(key, schema);
                }
            } else {
                queue.push(schema);
            }
        }

        while let Some(cur) = queue.pop() {
            let key = (cur.premise.clone(), cur.output_clause.clone());
            if !expanded.insert(key.clone()) {
                continue;
            }
            let cur_sup = cur.total_support;
            let mut improving = Vec::new();
            for drop_idx in 0..cur.premise.len() {
                let Some(gen_spec) = drop_clause_and_recanonicalize(&cur.premise, &cur.output_clause, cur.entity_output_var, drop_idx) else {
                    continue;
                };
                let cand = cache_l1
                    .entry((gen_spec.premise.clone(), gen_spec.output_clause.clone()))
                    .or_insert_with(|| self.score_candidate_schema(SchemaTier::Level1, gen_spec, &ctx))
                    .clone();
                if cand.total_support > cur_sup {
                    let margin = bic_split_margin(&cand, &cur);
                    if margin < 0.0 {
                        improving.push((-margin, cand));
                    }
                }
            }
            if improving.is_empty() {
                if cur_sup >= 2 {
                    optima_l1.insert(key, cur);
                }
            } else {
                improving.sort_by(|left, right| right.0.total_cmp(&left.0));
                for (_, next_schema) in improving.into_iter().take(GENERALIZATION_BEAM_WIDTH) {
                    let next_key = (next_schema.premise.clone(), next_schema.output_clause.clone());
                    if !expanded.contains(&next_key) {
                        queue.push(next_schema);
                    }
                }
            }
        }

        let mut level1 = prune_by_bic_mdl(optima_l1.values().cloned().collect(), &global_prior, num_classes);

        // Step 5 (Section 4): BIC-verified concrete-entity exception schemas.
        // Inspect all converged Level-1 optima (not only already-pruned ones),
        // because a 100%-coverage general premise has zero gain over the global
        // prior on its own yet can still have a strong recurring-entity exception.
        if !signature.entity_output && num_classes > 1 {
            let mut exceptions = BTreeMap::<(Vec<Vec<SchemaToken>>, Vec<SchemaToken>), InducedSchema>::new();
            for parent in optima_l1.values() {
                let parent_sources: BTreeSet<&QuestionSource> = parent.support.values().flat_map(|list| list.iter().map(|entry| &entry.source)).collect();
                let mut anchor_weights = BTreeMap::<String, usize>::new();
                for case in &concrete {
                    if parent_sources.contains(&case.source) {
                        if let Some((anchor_name, _)) = case.anchors.first() {
                            *anchor_weights.entry(anchor_name.clone()).or_insert(0) += case.weight;
                        }
                    }
                }
                for (anchor_name, weight) in anchor_weights {
                    if weight < 2 || weight >= parent.total_support {
                        continue;
                    }
                    let pinned_spec = SchemaSpec {
                        premise: pin_anchor_entity(&parent.premise, &anchor_name),
                        output_clause: pin_anchor_tokens(&parent.output_clause, &anchor_name),
                        num_entity_vars: parent.num_entity_vars,
                        num_rel_vars: 0,
                        entity_output_var: parent.entity_output_var,
                    };
                    let key = (pinned_spec.premise.clone(), pinned_spec.output_clause.clone());
                    if exceptions.contains_key(&key) {
                        continue;
                    }
                    let candidate = self.score_candidate_schema(SchemaTier::Level1, pinned_spec, &ctx);
                    if candidate.total_support >= 2
                        && data_loo_gain(&candidate, &global_prior, num_classes) >= CLAUSE_MDL_BITS
                        && bic_split_margin(parent, &candidate) > 0.0
                    {
                        exceptions.insert(key, candidate);
                    }
                }
            }
            if !exceptions.is_empty() {
                level1.extend(exceptions.into_values());
                level1.sort_by_key(|schema| (schema.loo_centibits, Reverse(schema.total_support)));
            }
        }

        // Step 6 (Section 4): Self-similar Level-2 induction across disjoint relation domains.
        let mut candidate_l2 = BTreeSet::<SchemaSpec>::new();
        for i in 0..level1.len() {
            if schema_has_concrete_entity(&level1[i]) {
                continue;
            }
            let rels_i = schema_relation_vocab(&level1[i].premise);
            if rels_i.is_empty() {
                continue;
            }
            for j in (i + 1)..level1.len() {
                if schema_has_concrete_entity(&level1[j]) {
                    continue;
                }
                let rels_j = schema_relation_vocab(&level1[j].premise);
                if rels_j.is_empty() || !rels_i.is_disjoint(&rels_j) {
                    continue;
                }
                let sa = schema_premise_to_mcs_atoms(&level1[i].premise);
                let sb = schema_premise_to_mcs_atoms(&level1[j].premise);
                let anchor_pairs = signature
                    .anchor_positions
                    .iter()
                    .filter_map(|&pos| {
                        Some((schema_token_to_mcs_atom(level1[i].output_clause.get(pos)?)?, schema_token_to_mcs_atom(level1[j].output_clause.get(pos)?)?))
                    })
                    .collect::<Vec<_>>();
                let mcs = max_common_connected_subgraph(&sa, &sb, &anchor_pairs, false, true, step_budget);
                if mcs.matched_pairs.is_empty() {
                    continue;
                }
                if let Some(l2) = canonicalize_l2_from_l1(&level1[i], &mcs.matched_pairs, signature) {
                    if !l2.premise.is_empty() && l2.num_rel_vars > 0 {
                        candidate_l2.insert(l2);
                    }
                }
            }
        }

        let mut level2 = Vec::new();
        for spec in candidate_l2 {
            let schema = self.score_candidate_schema(SchemaTier::Level2, spec, &ctx);
            if schema.total_support >= 4 {
                level2.push(schema);
            }
        }
        let level2 = prune_by_bic_mdl(level2, &global_prior, num_classes);

        TargetGroupSchemas { level1, level2, concrete_outcomes }
    }

    fn schema_source_alignments(
        &mut self,
        var_to_query_entity: &BTreeMap<usize, ConceptId>,
        var_to_source_entity: &BTreeMap<usize, ConceptId>,
        rel_alignments: &[CompletionAlignment],
    ) -> Vec<CompletionAlignment> {
        let mut alignments = Vec::with_capacity(var_to_query_entity.len() + rel_alignments.len());
        for (&var_idx, q_id) in var_to_query_entity {
            if let Some(case_id) = var_to_source_entity.get(&var_idx) {
                if q_id != case_id {
                    alignments.push(CompletionAlignment::new(q_id.clone(), case_id.clone()));
                }
            } else {
                let var_id = self.reference_entity_var(&format!("e{var_idx}"));
                alignments.push(CompletionAlignment::new(q_id.clone(), var_id));
            }
        }
        alignments.extend(rel_alignments.iter().cloned());
        alignments
    }

    fn score_candidate_schema(&mut self, tier: SchemaTier, spec: SchemaSpec, ctx: &GroupContext<'_>) -> InducedSchema {
        let concept = self.materialize_schema_concept(&spec.premise, &spec.output_clause);
        let mut support = BTreeMap::<OutcomeKey, Vec<SchemaSupportEntry>>::new();
        let mut outcome_support = BTreeMap::<ConceptId, usize>::new();
        let mut total_support = 0_usize;

        for case in ctx.concrete {
            if let Some(var_to_ent) =
                schema_embeds_in_case(&spec.premise, &spec.output_clause, ctx.signature, case, spec.num_entity_vars, spec.num_rel_vars, ctx.step_budget)
            {
                if let Some(out_var) = spec.entity_output_var {
                    let Some(bound_name) = var_to_ent.get(&out_var) else {
                        continue;
                    };
                    if self.get_entity(&case.raw_output) != Some(bound_name.as_str()) {
                        continue;
                    }
                }
                let var_entities: BTreeMap<usize, ConceptId> =
                    var_to_ent.into_iter().filter_map(|(var_idx, ent_name)| case.entity_by_key.get(&ent_name).cloned().map(|id| (var_idx, id))).collect();
                let key = case_outcome_key(case, ctx.signature);
                support.entry(key).or_default().push(SchemaSupportEntry { source: case.source.clone(), weight: case.weight, var_entities });
                let display_outcome =
                    if let Some(out_var) = spec.entity_output_var { self.reference_entity_var(&format!("e{out_var}")) } else { case.raw_output.clone() };
                *outcome_support.entry(display_outcome).or_insert(0) += case.weight;
                total_support += case.weight;
            }
        }

        let mut schema = InducedSchema {
            tier,
            concept,
            premise: spec.premise,
            output_clause: spec.output_clause,
            num_entity_vars: spec.num_entity_vars,
            entity_output_var: spec.entity_output_var,
            support,
            outcome_support,
            total_support,
            loo_centibits: u32::MAX,
        };
        schema.loo_centibits = loo_centibits_per_case(&schema, ctx.global_prior, ctx.num_classes);
        schema
    }

    fn materialize_schema_concept(&mut self, premise: &[Vec<SchemaToken>], output_clause: &[SchemaToken]) -> ConceptId {
        let mut map = ConceptMap::new();
        for clause in premise.iter().map(Vec::as_slice).chain(std::iter::once(output_clause)) {
            let components = clause.iter().map(|token| self.materialize_schema_token(token)).collect::<Vec<_>>();
            let ordered = self.reference_ordered(components);
            let _ = self.add_union_concept(&mut map, ordered, false, Relevance::DEFAULT);
        }
        self.reference_map(&map).expect("nonempty schema concept")
    }

    fn materialize_schema_token(&mut self, token: &SchemaToken) -> ConceptId {
        match token {
            SchemaToken::EntityVar(index) => self.reference_entity_var(&format!("e{index}")),
            SchemaToken::ConcreteEntity(name) => self.reference_entity(name),
            SchemaToken::VocabVar(index) => self.reference_vocab_var(&format!("r{index}")),
            SchemaToken::Vocab(name) => self.reference_name(name),
            SchemaToken::Output => self.reference_percept("out"),
        }
    }

    fn extract_ordered_clauses(&self, concept: &ConceptId) -> Option<Vec<Vec<ConceptId>>> {
        if let Some(components) = concept.0.ordered_components() {
            return Some(vec![components.to_vec()]);
        }
        if !matches!(concept.0.kind, ConceptKind::Unordered) || concept.0.subconcepts.values().any(|relevance| *relevance != Relevance::DEFAULT) {
            return None;
        }
        let clauses = concept.0.subconcepts.keys().map(|member| member.0.ordered_components().map(<[ConceptId]>::to_vec)).collect::<Option<Vec<_>>>()?;
        (!clauses.is_empty()).then_some(clauses)
    }

    pub(super) fn extract_cases_from_concept(
        &self,
        graph_concept: &ConceptId,
        source: &QuestionSource,
        weight: usize,
        query_sig: &OutputSignature,
    ) -> Vec<ExtractedCase> {
        let Some(clauses) = self.extract_ordered_clauses(graph_concept) else {
            return Vec::new();
        };
        if clauses.len() < 2 {
            return Vec::new();
        }
        let mut results = Vec::new();
        for (out_idx, out_clause) in clauses.iter().enumerate() {
            if out_clause.len() != query_sig.width {
                continue;
            }
            if !query_sig.fixed_vocab.iter().all(|(pos, name)| self.get_name(&out_clause[*pos]) == Some(name.as_str())) {
                continue;
            }
            let Some(anchors) = query_sig
                .anchor_positions
                .iter()
                .map(|&pos| Some((self.get_entity(&out_clause[pos])?.to_owned(), out_clause[pos].clone())))
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let raw_output = out_clause[query_sig.out_pos].clone();
            let mut entity_by_key = BTreeMap::new();
            for (name, id) in &anchors {
                entity_by_key.insert(name.clone(), id.clone());
            }
            if let Some(name) = self.get_entity(&raw_output) {
                entity_by_key.insert(name.to_owned(), raw_output.clone());
            }
            let mut premise = Vec::with_capacity(clauses.len() - 1);
            for (index, clause) in clauses.iter().enumerate() {
                if index == out_idx {
                    continue;
                }
                // Skip non-atomic auxiliary clauses (e.g. nested structured summaries)
                // so the atomic relational graph of the experience still matches cleanly.
                let Some(atoms) = clause
                    .iter()
                    .map(|component| match &component.0.kind {
                        ConceptKind::Entity(name) => Some(McsAtom::Entity(name.clone())),
                        ConceptKind::Named(name) => Some(McsAtom::Vocab(name.clone())),
                        _ => None,
                    })
                    .collect::<Option<Vec<_>>>()
                else {
                    continue;
                };
                for component in clause {
                    if let ConceptKind::Entity(name) = &component.0.kind {
                        entity_by_key.insert(name.clone(), component.clone());
                    }
                }
                premise.push(atoms);
            }
            if premise.is_empty() {
                continue;
            }
            premise.sort();
            results.push(ExtractedCase { source: source.clone(), weight, anchors, raw_output, premise, entity_by_key });
        }
        results
    }

    pub(super) fn extract_cases_for_signature(&self, source: &QuestionSource, weight: usize, signature: &OutputSignature) -> Vec<ExtractedCase> {
        self.extract_cases_from_concept(&source.concept, source, weight, signature)
            .into_iter()
            .filter(|case| matches!(case.raw_output.0.kind, ConceptKind::Entity(_)) == signature.entity_output)
            .collect()
    }

    pub(super) fn extract_cases_for_signature_from_concept(
        &self,
        graph_concept: &ConceptId,
        source: &QuestionSource,
        weight: usize,
        signature: &OutputSignature,
    ) -> Vec<ExtractedCase> {
        self.extract_cases_from_concept(graph_concept, source, weight, signature)
            .into_iter()
            .filter(|case| matches!(case.raw_output.0.kind, ConceptKind::Entity(_)) == signature.entity_output)
            .collect()
    }
}

fn build_source_completion(
    question: &ConceptId,
    output_percept: &ConceptId,
    output_value: ConceptId,
    source: &QuestionSource,
    grade: CompletionGrade,
    alignments: Vec<CompletionAlignment>,
    schema: Option<ConceptId>,
) -> Completion {
    let assignment = ProjectionAssignment::from([(output_percept.clone(), output_value)]);
    let routes = BTreeSet::from([CompletionRoute::default()]);
    let evidence = CompletionEvidence::from_parts(CompletionEvidenceParts {
        source: source.clone(),
        clause: question.clone(),
        matched: source.concept.clone(),
        routes: routes.clone(),
        source_route_products: routes,
        assignment: assignment.clone(),
        remainders: BTreeSet::new(),
    });
    Completion::from_parts(assignment, vec![evidence], Vec::new(), grade, alignments).with_schema(schema)
}

fn record_finest_schema_match(
    best: &mut SchemaMatchMap,
    source: QuestionSource,
    output_value: ConceptId,
    grade: CompletionGrade,
    schema: Option<ConceptId>,
    alignments: Vec<CompletionAlignment>,
) {
    // Deduplicate by concrete experience so each experience contributes at most
    // once at its finest matched grade.
    match best.get_mut(&source) {
        Some(entry) => {
            if grade < entry.1 {
                *entry = (output_value, grade, schema, alignments);
            }
        }
        None => {
            best.insert(source, (output_value, grade, schema, alignments));
        }
    }
}

fn case_outcome_key(case: &ExtractedCase, signature: &OutputSignature) -> OutcomeKey {
    if signature.entity_output {
        OutcomeKey::EntityVar(0)
    } else if let ConceptKind::Named(name) = &case.raw_output.0.kind {
        OutcomeKey::Vocab(name.clone())
    } else {
        OutcomeKey::Vocab(String::new())
    }
}

fn schema_token_to_mcs_atom(token: &SchemaToken) -> Option<McsAtom> {
    match token {
        SchemaToken::EntityVar(index) => Some(McsAtom::EntityVar(*index)),
        SchemaToken::ConcreteEntity(name) => Some(McsAtom::Entity(name.clone())),
        SchemaToken::VocabVar(index) => Some(McsAtom::VocabVar(*index)),
        SchemaToken::Vocab(name) => Some(McsAtom::Vocab(name.clone())),
        SchemaToken::Output => None,
    }
}

fn schema_premise_to_mcs_atoms(premise: &[Vec<SchemaToken>]) -> Vec<Vec<McsAtom>> {
    premise.iter().map(|clause| clause.iter().filter_map(schema_token_to_mcs_atom).collect()).collect()
}

fn schema_has_concrete_entity(schema: &InducedSchema) -> bool {
    schema.premise.iter().chain(std::iter::once(&schema.output_clause)).flatten().any(|token| matches!(token, SchemaToken::ConcreteEntity(_)))
}

fn pin_anchor_entity(premise: &[Vec<SchemaToken>], anchor_name: &str) -> Vec<Vec<SchemaToken>> {
    let mut pinned: Vec<Vec<SchemaToken>> = premise.iter().map(|clause| pin_anchor_tokens(clause, anchor_name)).collect();
    pinned.sort();
    pinned.dedup();
    pinned
}

fn pin_anchor_tokens(tokens: &[SchemaToken], anchor_name: &str) -> Vec<SchemaToken> {
    tokens
        .iter()
        .map(|token| match token {
            SchemaToken::EntityVar(0) => SchemaToken::ConcreteEntity(anchor_name.to_owned()),
            other => other.clone(),
        })
        .collect()
}

fn canonicalize_schema_from_case(case: &ExtractedCase, signature: &OutputSignature, matched_pairs: &[(usize, usize)]) -> Option<SchemaSpec> {
    let mut var_map = BTreeMap::<String, usize>::new();
    for (anchor_name, _) in &case.anchors {
        if !var_map.contains_key(anchor_name) {
            let next = var_map.len();
            var_map.insert(anchor_name.clone(), next);
        }
    }

    let mut raw_clauses: Vec<&Vec<McsAtom>> = matched_pairs.iter().map(|&(ia, _)| &case.premise[ia]).collect();
    raw_clauses.sort();
    for _ in 0..raw_clauses.len() {
        for clause in &raw_clauses {
            if clause.iter().any(|atom| matches!(atom, McsAtom::Entity(name) if var_map.contains_key(name))) {
                for atom in *clause {
                    if let McsAtom::Entity(name) = atom {
                        if !var_map.contains_key(name) {
                            let next = var_map.len();
                            var_map.insert(name.clone(), next);
                        }
                    }
                }
            }
        }
    }
    for clause in &raw_clauses {
        for atom in *clause {
            if let McsAtom::Entity(name) = atom {
                if !var_map.contains_key(name) {
                    let next = var_map.len();
                    var_map.insert(name.clone(), next);
                }
            }
        }
    }

    let mut premise: Vec<Vec<SchemaToken>> = raw_clauses
        .into_iter()
        .map(|clause| {
            clause
                .iter()
                .map(|atom| match atom {
                    McsAtom::Entity(name) => SchemaToken::EntityVar(var_map[name]),
                    McsAtom::Vocab(name) => SchemaToken::Vocab(name.clone()),
                    McsAtom::EntityVar(v) => SchemaToken::EntityVar(*v),
                    McsAtom::VocabVar(r) => SchemaToken::VocabVar(*r),
                })
                .collect()
        })
        .collect();
    premise.sort();
    premise.dedup();

    let entity_output_var = if signature.entity_output {
        let ConceptKind::Entity(out_name) = &case.raw_output.0.kind else {
            return None;
        };
        Some(*var_map.get(out_name)?)
    } else {
        None
    };

    let mut output_clause = vec![SchemaToken::Output; signature.width];
    for (pos, name) in &signature.fixed_vocab {
        output_clause[*pos] = SchemaToken::Vocab(name.clone());
    }
    for (&pos, (anchor_name, _)) in signature.anchor_positions.iter().zip(case.anchors.iter()) {
        output_clause[pos] = SchemaToken::EntityVar(var_map[anchor_name]);
    }
    output_clause[signature.out_pos] = match entity_output_var {
        Some(var_idx) => SchemaToken::EntityVar(var_idx),
        None => SchemaToken::Output,
    };

    Some(SchemaSpec { premise, output_clause, num_entity_vars: var_map.len(), num_rel_vars: 0, entity_output_var })
}

fn canonicalize_l2_from_l1(source_l1: &InducedSchema, matched_pairs: &[(usize, usize)], signature: &OutputSignature) -> Option<SchemaSpec> {
    let mut raw_clauses: Vec<&Vec<SchemaToken>> = matched_pairs.iter().map(|&(ia, _)| &source_l1.premise[ia]).collect();
    raw_clauses.sort();

    let mut var_map = BTreeMap::<usize, usize>::new();
    for &pos in &signature.anchor_positions {
        if let Some(SchemaToken::EntityVar(v)) = source_l1.output_clause.get(pos) {
            let next = var_map.len();
            var_map.entry(*v).or_insert(next);
        }
    }
    for _ in 0..raw_clauses.len() {
        for clause in &raw_clauses {
            if clause.iter().any(|token| matches!(token, SchemaToken::EntityVar(v) if var_map.contains_key(v))) {
                for token in *clause {
                    if let SchemaToken::EntityVar(v) = token {
                        if !var_map.contains_key(v) {
                            let next = var_map.len();
                            var_map.insert(*v, next);
                        }
                    }
                }
            }
        }
    }

    let mut rel_map = BTreeMap::<String, usize>::new();
    let mut premise = raw_clauses
        .into_iter()
        .map(|clause| {
            let is_binary = is_binary_schema_clause(clause);
            clause
                .iter()
                .enumerate()
                .map(|(pos, token)| match token {
                    SchemaToken::EntityVar(v) => SchemaToken::EntityVar(var_map[v]),
                    SchemaToken::Vocab(name) if is_binary && pos == 1 => {
                        let next = rel_map.len();
                        let rid = *rel_map.entry(name.clone()).or_insert(next);
                        SchemaToken::VocabVar(rid)
                    }
                    other => other.clone(),
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    premise.sort();
    premise.dedup();

    let entity_output_var = match source_l1.entity_output_var {
        Some(old_var) => Some(*var_map.get(&old_var)?),
        None => None,
    };
    let output_clause = source_l1
        .output_clause
        .iter()
        .map(|token| match token {
            SchemaToken::EntityVar(v) => SchemaToken::EntityVar(var_map[v]),
            other => other.clone(),
        })
        .collect();

    Some(SchemaSpec { premise, output_clause, num_entity_vars: var_map.len(), num_rel_vars: rel_map.len(), entity_output_var })
}

fn drop_clause_and_recanonicalize(
    premise: &[Vec<SchemaToken>],
    output_clause: &[SchemaToken],
    entity_output_var: Option<usize>,
    drop_idx: usize,
) -> Option<SchemaSpec> {
    if premise.len() <= 1 {
        return None;
    }
    let remaining: Vec<&Vec<SchemaToken>> = premise.iter().enumerate().filter(|&(index, _)| index != drop_idx).map(|(_, clause)| clause).collect();
    let mut anchor_vars = Vec::new();
    for token in output_clause {
        if let SchemaToken::EntityVar(v) = token {
            if Some(*v) != entity_output_var && !anchor_vars.contains(v) {
                anchor_vars.push(*v);
            }
        }
    }
    if anchor_vars.is_empty() {
        anchor_vars.push(0);
    }

    let mut reachable_vars: BTreeSet<usize> = anchor_vars.iter().copied().collect();
    let mut kept = vec![false; remaining.len()];
    let mut changed = true;
    while changed {
        changed = false;
        for (index, clause) in remaining.iter().enumerate() {
            if kept[index] {
                continue;
            }
            if clause.iter().any(|token| matches!(token, SchemaToken::EntityVar(v) if reachable_vars.contains(v))) {
                kept[index] = true;
                changed = true;
                for token in *clause {
                    if let SchemaToken::EntityVar(v) = token {
                        reachable_vars.insert(*v);
                    }
                }
            }
        }
    }
    if kept.iter().any(|&flag| !flag) {
        return None;
    }
    if let Some(out_var) = entity_output_var {
        if !reachable_vars.contains(&out_var) {
            return None;
        }
    }

    let mut var_map = BTreeMap::<usize, usize>::new();
    for v in anchor_vars {
        let next = var_map.len();
        var_map.entry(v).or_insert(next);
    }
    for _ in 0..remaining.len() {
        for clause in &remaining {
            if clause.iter().any(|token| matches!(token, SchemaToken::EntityVar(v) if var_map.contains_key(v))) {
                for token in *clause {
                    if let SchemaToken::EntityVar(v) = token {
                        if !var_map.contains_key(v) {
                            let next = var_map.len();
                            var_map.insert(*v, next);
                        }
                    }
                }
            }
        }
    }
    let remap = |token: &SchemaToken| match token {
        SchemaToken::EntityVar(v) => SchemaToken::EntityVar(*var_map.get(v).unwrap_or(v)),
        other => other.clone(),
    };
    let mut new_premise: Vec<Vec<SchemaToken>> = remaining.into_iter().map(|clause| clause.iter().map(remap).collect()).collect();
    new_premise.sort();
    new_premise.dedup();
    let new_out = output_clause.iter().map(remap).collect();
    let new_ent_out = entity_output_var.map(|v| var_map[&v]);
    Some(SchemaSpec { premise: new_premise, output_clause: new_out, num_entity_vars: var_map.len(), num_rel_vars: 0, entity_output_var: new_ent_out })
}

/// Checks whether `premise` embeds completely into `case.premise`, returning
/// the matched `EntityVar -> entity_name` map on success.
fn schema_embeds_in_case(
    premise: &[Vec<SchemaToken>],
    output_clause: &[SchemaToken],
    signature: &OutputSignature,
    case: &ExtractedCase,
    num_entity_vars: usize,
    num_rel_vars: usize,
    step_budget: usize,
) -> Option<BTreeMap<usize, String>> {
    if premise.len() > case.premise.len() {
        return None;
    }

    let mut ent_var_to_val: Vec<Option<&str>> = vec![None; num_entity_vars.max(1)];
    let mut val_to_ent_var = BTreeMap::<&str, usize>::new();
    for (&pos, (anchor_name, _)) in signature.anchor_positions.iter().zip(case.anchors.iter()) {
        match output_clause.get(pos)? {
            SchemaToken::EntityVar(v) => {
                if let Some(prev) = ent_var_to_val[*v] {
                    if prev != anchor_name.as_str() {
                        return None;
                    }
                } else if let Some(&other) = val_to_ent_var.get(anchor_name.as_str()) {
                    if other != *v {
                        return None;
                    }
                } else {
                    ent_var_to_val[*v] = Some(anchor_name.as_str());
                    val_to_ent_var.insert(anchor_name.as_str(), *v);
                }
            }
            SchemaToken::ConcreteEntity(expected) => {
                if expected != anchor_name {
                    return None;
                }
            }
            _ => return None,
        }
    }

    let mut cands = Vec::with_capacity(premise.len());
    for sc in premise {
        let mut hits = Vec::new();
        for (ci, cc) in case.premise.iter().enumerate() {
            if sc.len() != cc.len() {
                continue;
            }
            let ok = sc.iter().zip(cc.iter()).all(|(st, ct)| match (st, ct) {
                (SchemaToken::EntityVar(_), McsAtom::Entity(_)) => true,
                (SchemaToken::ConcreteEntity(a), McsAtom::Entity(b)) => a == b,
                (SchemaToken::VocabVar(_), McsAtom::Vocab(_)) => true,
                (SchemaToken::Vocab(a), McsAtom::Vocab(b)) => a == b,
                _ => false,
            });
            if ok {
                hits.push(ci);
            }
        }
        if hits.is_empty() {
            return None;
        }
        cands.push(hits);
    }

    let mut remaining: Vec<usize> = (0..premise.len()).collect();
    let mut order = Vec::with_capacity(premise.len());
    let mut bound: BTreeSet<usize> = val_to_ent_var.values().copied().collect();
    while !remaining.is_empty() {
        let best_pos = remaining
            .iter()
            .enumerate()
            .min_by_key(|(_, &si)| {
                let vars: BTreeSet<usize> = premise[si]
                    .iter()
                    .filter_map(|t| match t {
                        SchemaToken::EntityVar(v) => Some(*v),
                        _ => None,
                    })
                    .collect();
                let shared = vars.intersection(&bound).count();
                (usize::from(shared == 0), Reverse(shared), cands[si].len(), si)
            })
            .map(|(pos, _)| pos)
            .unwrap();
        let chosen = remaining.remove(best_pos);
        for token in &premise[chosen] {
            if let SchemaToken::EntityVar(v) = token {
                bound.insert(*v);
            }
        }
        order.push(chosen);
    }

    struct EmbedState<'a> {
        premise: &'a [Vec<SchemaToken>],
        case_premise: &'a [Vec<McsAtom>],
        cands: &'a [Vec<usize>],
        order: &'a [usize],
        step_budget: usize,
        used_case: Vec<bool>,
        ent_var_to_val: Vec<Option<&'a str>>,
        val_to_ent_var: BTreeMap<&'a str, usize>,
        rel_var_to_val: Vec<Option<&'a str>>,
        val_to_rel_var: BTreeMap<&'a str, usize>,
        steps: usize,
    }

    impl<'a> EmbedState<'a> {
        fn dfs(&mut self, depth: usize) -> bool {
            if depth == self.order.len() {
                return true;
            }
            if self.steps >= self.step_budget {
                return false;
            }
            self.steps += 1;

            let si = self.order[depth];
            let sc = &self.premise[si];
            for &ci in &self.cands[si] {
                if self.used_case[ci] {
                    continue;
                }
                let cc = &self.case_premise[ci];
                let mut ok = true;
                let mut set_ents = Vec::new();
                let mut set_rels = Vec::new();

                for (st, ct) in sc.iter().zip(cc.iter()) {
                    match (st, ct) {
                        (SchemaToken::EntityVar(v), McsAtom::Entity(name)) => {
                            if let Some(prev) = self.ent_var_to_val[*v] {
                                if prev != name.as_str() {
                                    ok = false;
                                    break;
                                }
                            } else if let Some(&other_v) = self.val_to_ent_var.get(name.as_str()) {
                                if other_v != *v {
                                    ok = false;
                                    break;
                                }
                            } else {
                                self.ent_var_to_val[*v] = Some(name.as_str());
                                self.val_to_ent_var.insert(name.as_str(), *v);
                                set_ents.push((*v, name.as_str()));
                            }
                        }
                        (SchemaToken::VocabVar(r), McsAtom::Vocab(name)) => {
                            if let Some(prev) = self.rel_var_to_val[*r] {
                                if prev != name.as_str() {
                                    ok = false;
                                    break;
                                }
                            } else if let Some(&other_r) = self.val_to_rel_var.get(name.as_str()) {
                                if other_r != *r {
                                    ok = false;
                                    break;
                                }
                            } else {
                                self.rel_var_to_val[*r] = Some(name.as_str());
                                self.val_to_rel_var.insert(name.as_str(), *r);
                                set_rels.push((*r, name.as_str()));
                            }
                        }
                        _ => {}
                    }
                }

                if ok {
                    self.used_case[ci] = true;
                    if self.dfs(depth + 1) {
                        return true;
                    }
                    self.used_case[ci] = false;
                }
                for (v, val) in set_ents {
                    self.ent_var_to_val[v] = None;
                    self.val_to_ent_var.remove(val);
                }
                for (r, val) in set_rels {
                    self.rel_var_to_val[r] = None;
                    self.val_to_rel_var.remove(val);
                }
            }
            false
        }
    }

    let mut state = EmbedState {
        premise,
        case_premise: &case.premise,
        cands: &cands,
        order: &order,
        step_budget,
        used_case: vec![false; case.premise.len()],
        ent_var_to_val,
        val_to_ent_var,
        rel_var_to_val: vec![None; num_rel_vars],
        val_to_rel_var: BTreeMap::new(),
        steps: 0,
    };
    if !state.dfs(0) {
        return None;
    }
    Some(state.ent_var_to_val.into_iter().enumerate().filter_map(|(v, name)| Some((v, name?.to_owned()))).collect())
}

fn case_relation_vocab(premise: &[Vec<McsAtom>]) -> BTreeSet<String> {
    let mut rels = BTreeSet::new();
    for clause in premise {
        if is_binary_rel_clause(clause) {
            if let McsAtom::Vocab(name) = &clause[1] {
                rels.insert(name.clone());
            }
        }
    }
    rels
}

fn schema_relation_vocab(premise: &[Vec<SchemaToken>]) -> BTreeSet<String> {
    let mut rels = BTreeSet::new();
    for clause in premise {
        if is_binary_schema_clause(clause) {
            if let SchemaToken::Vocab(name) = &clause[1] {
                rels.insert(name.clone());
            }
        }
    }
    rels
}

fn relation_domain_components(case_rels: &[BTreeSet<String>]) -> Vec<usize> {
    let n = case_rels.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    for i in 0..n {
        if case_rels[i].is_empty() {
            continue;
        }
        for j in (i + 1)..n {
            if !case_rels[i].is_disjoint(&case_rels[j]) {
                let ri = find(&mut parent, i);
                let rj = find(&mut parent, j);
                if ri != rj {
                    parent[rj] = ri;
                }
            }
        }
    }
    let mut root_to_id = BTreeMap::<usize, usize>::new();
    (0..n)
        .map(|i| {
            let root = find(&mut parent, i);
            let next = root_to_id.len();
            *root_to_id.entry(root).or_insert(next)
        })
        .collect()
}

fn loo_bits_on_schema(schema: &InducedSchema, global_prior: &BTreeMap<OutcomeKey, f64>, num_classes: usize) -> f64 {
    let n_pred = schema.total_support as f64;
    let m = num_classes as f64;
    let mut bits = 0.0_f64;
    for (label, sources) in &schema.support {
        let p0 = global_prior.get(label).copied().unwrap_or(1.0 / m);
        let label_total: usize = sources.iter().map(|entry| entry.weight).sum();
        let c_other = (label_total as f64 - 1.0).max(0.0);
        let n_other = (n_pred - 1.0).max(0.0);
        let p = (c_other + m * p0) / (n_other + m);
        bits += (label_total as f64) * (-p.max(1e-9).log2());
    }
    bits
}

fn prior_bits_on_schema(schema: &InducedSchema, global_prior: &BTreeMap<OutcomeKey, f64>, num_classes: usize) -> f64 {
    let m = num_classes as f64;
    let mut bits = 0.0_f64;
    for (label, sources) in &schema.support {
        let p0 = global_prior.get(label).copied().unwrap_or(1.0 / m);
        let label_total: usize = sources.iter().map(|entry| entry.weight).sum();
        bits += (label_total as f64) * (-p0.max(1e-9).log2());
    }
    bits
}

fn data_loo_gain(schema: &InducedSchema, global_prior: &BTreeMap<OutcomeKey, f64>, num_classes: usize) -> f64 {
    if schema.total_support < 2 {
        return f64::NEG_INFINITY;
    }
    prior_bits_on_schema(schema, global_prior, num_classes) - loo_bits_on_schema(schema, global_prior, num_classes)
}

fn loo_centibits_per_case(schema: &InducedSchema, global_prior: &BTreeMap<OutcomeKey, f64>, num_classes: usize) -> u32 {
    if schema.total_support == 0 {
        return u32::MAX;
    }
    let total_loo = loo_bits_on_schema(schema, global_prior, num_classes);
    ((total_loo / (schema.total_support as f64)).max(0.0) * 100.0).round() as u32
}

fn total_entropy_bits(counts: &[usize]) -> f64 {
    let n: usize = counts.iter().sum();
    if n == 0 {
        return 0.0;
    }
    let nf = n as f64;
    counts.iter().filter(|&&c| c > 0).map(|&c| (c as f64) * (nf / (c as f64)).log2()).sum()
}

fn bic_split_margin(parent: &InducedSchema, child: &InducedSchema) -> f64 {
    let labels: BTreeSet<&OutcomeKey> = parent.support.keys().chain(child.support.keys()).collect();
    let mut p_counts = Vec::with_capacity(labels.len());
    let mut c_counts = Vec::with_capacity(labels.len());
    let mut r_counts = Vec::with_capacity(labels.len());

    for label in labels {
        let p_map: BTreeMap<&QuestionSource, usize> =
            parent.support.get(label).into_iter().flat_map(|v| v.iter().map(|entry| (&entry.source, entry.weight))).collect();
        let c_map: BTreeMap<&QuestionSource, usize> =
            child.support.get(label).into_iter().flat_map(|v| v.iter().map(|entry| (&entry.source, entry.weight))).collect();
        let pc: usize = p_map.values().sum();
        let cc: usize = c_map.values().sum();
        let rc: usize = p_map.iter().filter(|(s, _)| !c_map.contains_key(*s)).map(|(_, w)| *w).sum();
        if pc > 0 {
            p_counts.push(pc);
        }
        if cc > 0 {
            c_counts.push(cc);
        }
        if rc > 0 {
            r_counts.push(rc);
        }
    }
    let n_p: usize = p_counts.iter().sum();
    let k_active = p_counts.len();
    if n_p < 2 || k_active <= 1 {
        return -1.0;
    }
    let mi_bits = total_entropy_bits(&p_counts) - (total_entropy_bits(&c_counts) + total_entropy_bits(&r_counts));
    let bic_penalty = 0.5 * ((k_active - 1) as f64) * (n_p as f64).log2();
    let extra_clauses = child.specificity().saturating_sub(parent.specificity()).max(1) as f64;
    mi_bits - (bic_penalty + CLAUSE_MDL_BITS * extra_clauses)
}

fn support_source_set(schema: &InducedSchema) -> BTreeSet<QuestionSource> {
    schema.support.values().flat_map(|list| list.iter().map(|entry| entry.source.clone())).collect()
}

fn prune_by_bic_mdl(schemas: Vec<InducedSchema>, global_prior: &BTreeMap<OutcomeKey, f64>, num_classes: usize) -> Vec<InducedSchema> {
    let mut viable = Vec::new();
    for schema in schemas {
        let gain = data_loo_gain(&schema, global_prior, num_classes);
        if (num_classes <= 1 && schema.total_support >= 2) || gain >= CLAUSE_MDL_BITS {
            let ids = support_source_set(&schema);
            viable.push((schema, ids));
        }
    }

    // Deduplicate identical concrete support sets, keeping the maximal invariant representative.
    viable.sort_by_key(|(schema, _)| (Reverse(schema.specificity()), Reverse(schema.total_support)));
    let mut deduped: Vec<(InducedSchema, BTreeSet<QuestionSource>)> = Vec::new();
    for (schema, ids) in viable {
        if !deduped.iter().any(|(_, existing_ids)| *existing_ids == ids) {
            deduped.push((schema, ids));
        }
    }

    // Keep a strict subset specialization only if it passes the BIC split test against every covering parent.
    deduped.sort_by_key(|(schema, _)| (Reverse(schema.total_support), schema.specificity()));
    let mut kept: Vec<(InducedSchema, BTreeSet<QuestionSource>)> = Vec::new();
    for (schema, ids) in deduped {
        let dominated = kept.iter().any(|(parent, p_ids)| ids.is_subset(p_ids) && bic_split_margin(parent, &schema) <= 0.0);
        if !dominated {
            kept.push((schema, ids));
        }
    }

    let mut result: Vec<InducedSchema> = kept.into_iter().map(|(schema, _)| schema).collect();
    result.sort_by_key(|schema| (schema.loo_centibits, Reverse(schema.total_support)));
    result
}

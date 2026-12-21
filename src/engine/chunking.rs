//! Explicit opt-in two-pass self-similar BIC hierarchical motif chunking.
//!
//! Large relational graphs (e.g. uncropped 50-clause molecules with symmetric
//! rings) saturate direct flat graph matching. Hierarchical chunking keeps
//! concrete experiences untouched and builds a disposable derived index:
//!
//! 1. **Pass 1 (Additive BIC Motif Discovery):** Scans each concrete experience
//!    matching the target output relation(s), extracts canonical 1-hop entity
//!    stars (and optionally 2-center bonded pairs), accumulates additive
//!    per-motif graph and outcome counts, selects motifs passing the multi-class
//!    Schwarz BIC mutual-information split test, and interns each motif as an
//!    inspectable variable-bearing Concept (`[M0]..[M{k-1}]`).
//! 2. **Pass 2 (Deterministic Re-Expression):** Re-expresses any concrete graph
//!    (training experience or incoming `@~` query) into a compact motif-level
//!    Concept graph anchored at the same root entity (`[size]`, `[has]`/`[motif]`/
//!    `[mult]`, and `[overlaps]`/`[bonded-to]` motif contacts).
//! 3. **Pass 3 (Unified Matcher + Tethered Provenance):** Consolidates and
//!    queries over the compact motif graphs via Pangine's existing unified
//!    specificity matcher (`SchemaL1` / `ConcretePartial` / `SchemaL2` /
//!    `GlobalBackoff`), while tethering every emitted completion back to the
//!    original concrete `QuestionSource` and its exact [`BipolarEvidence`].

use super::completion::merge_finest_completions_by_source;
use super::schema::{is_binary_rel_clause, AnchoredQuery, McsAtom, MemorySchemas, OutputSignature};
use super::{Completion, ConceptId, ConceptMap, ConceptSchemaView, Pangine, QuestionSource};
use crate::Relevance;
use std::collections::{BTreeMap, BTreeSet};

/// Maximum pairwise motif contact edges emitted per re-expressed graph.
const MAX_MOTIF_CONTACT_EDGES: usize = 12;

/// Configuration for opt-in two-pass hierarchical BIC motif chunking via
/// [`Pangine::consolidate_hierarchical`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkConfig {
    max_motifs: usize,
    min_graph_support: usize,
    include_pairs: bool,
    directed_edges: bool,
}

impl Default for ChunkConfig {
    fn default() -> Self {
        Self { max_motifs: 8, min_graph_support: 3, include_pairs: false, directed_edges: false }
    }
}

impl ChunkConfig {
    /// Creates a default chunking configuration (`max_motifs = 8`,
    /// `min_graph_support = 3`, `include_pairs = false`, `directed_edges = false`).
    pub const fn new() -> Self {
        Self { max_motifs: 8, min_graph_support: 3, include_pairs: false, directed_edges: false }
    }

    /// Sets the maximum number of Pass-1 BIC motifs retained per target signature.
    pub const fn with_max_motifs(mut self, max_motifs: usize) -> Self {
        self.max_motifs = max_motifs;
        self
    }

    /// Sets the minimum number of distinct training graphs a motif must appear in.
    pub const fn with_min_graph_support(mut self, min_graph_support: usize) -> Self {
        self.min_graph_support = min_graph_support;
        self
    }

    /// Enables or disables 2-center bonded pairs of 1-hop stars in Pass 1.
    pub const fn with_include_pairs(mut self, include_pairs: bool) -> Self {
        self.include_pairs = include_pairs;
        self
    }

    /// Controls whether internal entity-to-entity edges preserve orientation
    /// (`true`) or are treated as undirected bonds (`false`, default).
    pub const fn with_directed_edges(mut self, directed_edges: bool) -> Self {
        self.directed_edges = directed_edges;
        self
    }

    /// Returns the maximum number of Pass-1 motifs retained per target signature.
    pub const fn max_motifs(&self) -> usize {
        self.max_motifs
    }

    /// Returns the minimum training graph support required for a Pass-1 motif.
    pub const fn min_graph_support(&self) -> usize {
        self.min_graph_support
    }

    /// Returns whether 2-center bonded pairs are included in Pass 1.
    pub const fn include_pairs(&self) -> bool {
        self.include_pairs
    }

    /// Returns whether internal entity-to-entity edges preserve orientation.
    pub const fn directed_edges(&self) -> bool {
        self.directed_edges
    }
}

/// Summary returned by [`Pangine::consolidate_hierarchical`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HierarchicalSummary {
    motifs_discovered: usize,
    level1_schemas: usize,
    level2_schemas: usize,
    concrete_experiences: usize,
    output_groups: usize,
}

impl HierarchicalSummary {
    /// Returns the total number of Pass-1 BIC motifs discovered across target groups.
    pub const fn motifs_discovered(&self) -> usize {
        self.motifs_discovered
    }

    /// Returns the number of Pass-3 compositional Level-1 schemas retained.
    pub const fn level1_schemas(&self) -> usize {
        self.level1_schemas
    }

    /// Returns the number of Pass-3 compositional Level-2 schemas retained.
    pub const fn level2_schemas(&self) -> usize {
        self.level2_schemas
    }

    /// Returns the number of distinct concrete experiences inspected.
    pub const fn concrete_experiences(&self) -> usize {
        self.concrete_experiences
    }

    /// Returns the number of target output groups that built a hierarchical index.
    pub const fn output_groups(&self) -> usize {
        self.output_groups
    }
}

/// Public read-only view of one Pass-1 BIC-discovered Motif Concept.
#[derive(Clone, Debug, PartialEq)]
pub struct MotifView {
    label: ConceptId,
    concept: ConceptId,
    target_relation: String,
    graph_support: usize,
    total_occurrences: usize,
    outcome_support: BTreeMap<ConceptId, usize>,
    bic_score: f64,
}

impl MotifView {
    /// Returns the stable motif label Concept (for example `[M0]`).
    pub fn label(&self) -> &ConceptId {
        &self.label
    }

    /// Returns the inspectable variable-bearing Concept defining this motif.
    pub fn concept(&self) -> &ConceptId {
        &self.concept
    }

    /// Returns the target output relation this motif was discovered for.
    pub fn target_relation(&self) -> &str {
        &self.target_relation
    }

    /// Returns the number of distinct training experiences containing this motif.
    pub const fn graph_support(&self) -> usize {
        self.graph_support
    }

    /// Returns the total number of occurrences of this motif across training experiences.
    pub const fn total_occurrences(&self) -> usize {
        self.total_occurrences
    }

    /// Returns the per-outcome training experience support map for this motif.
    pub fn outcome_support(&self) -> &BTreeMap<ConceptId, usize> {
        &self.outcome_support
    }

    /// Returns the Schwarz BIC mutual-information split gain (in bits) above threshold.
    pub const fn bic_score(&self) -> f64 {
        self.bic_score
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum EdgeDir {
    Out,
    In,
}

type EntityAttrs = Vec<(String, String)>;
type StarBranch = (Option<EdgeDir>, String, EntityAttrs);

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum MotifKey {
    Star { attrs: EntityAttrs, branches: Vec<StarBranch> },
    BondedPair { left_star: String, rel: String, right_star: String },
}

impl MotifKey {
    fn short_label(&self) -> String {
        match self {
            Self::Star { attrs, branches } => {
                let attr_text = attrs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(",");
                let branch_text = branches
                    .iter()
                    .map(|(dir, rel, n_attrs)| {
                        let arrow = match dir {
                            None => "",
                            Some(EdgeDir::Out) => ">",
                            Some(EdgeDir::In) => "<",
                        };
                        let n_text = n_attrs.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(",");
                        format!("{arrow}{rel}:{n_text}")
                    })
                    .collect::<Vec<_>>()
                    .join(",");
                format!("{attr_text}({branch_text})")
            }
            Self::BondedPair { left_star, rel, right_star } => format!("{left_star}--{rel}--{right_star}"),
        }
    }

    fn intern_concept(&self, pangine: &mut Pangine) -> Option<ConceptId> {
        let mut clauses = ConceptMap::new();
        match self {
            Self::Star { attrs, branches } => {
                let center = pangine.reference_entity_var("a0");
                for (attr, val) in attrs {
                    let attr_id = pangine.reference_name(attr);
                    let val_id = pangine.reference_name(val);
                    let clause = pangine.reference_ordered(vec![center.clone(), attr_id, val_id]);
                    clauses.insert(clause, Relevance::DEFAULT);
                }
                for (index, (dir, rel, neighbor_attrs)) in branches.iter().enumerate() {
                    let neighbor = pangine.reference_entity_var(&format!("a{}", index + 1));
                    let rel_id = pangine.reference_name(rel);
                    let edge = match dir {
                        Some(EdgeDir::In) => pangine.reference_ordered(vec![neighbor.clone(), rel_id, center.clone()]),
                        None | Some(EdgeDir::Out) => pangine.reference_ordered(vec![center.clone(), rel_id, neighbor.clone()]),
                    };
                    clauses.insert(edge, Relevance::DEFAULT);
                    for (attr, val) in neighbor_attrs {
                        let attr_id = pangine.reference_name(attr);
                        let val_id = pangine.reference_name(val);
                        let clause = pangine.reference_ordered(vec![neighbor.clone(), attr_id, val_id]);
                        clauses.insert(clause, Relevance::DEFAULT);
                    }
                }
            }
            Self::BondedPair { left_star, rel, right_star } => {
                let m0 = pangine.reference_entity_var("m0");
                let m1 = pangine.reference_entity_var("m1");
                let motif_rel = pangine.reference_name("motif");
                let left_id = pangine.reference_name(left_star);
                let rel_id = pangine.reference_name(rel);
                let right_id = pangine.reference_name(right_star);
                let c0 = pangine.reference_ordered(vec![m0.clone(), motif_rel.clone(), left_id]);
                let c1 = pangine.reference_ordered(vec![m0, rel_id, m1.clone()]);
                let c2 = pangine.reference_ordered(vec![m1, motif_rel, right_id]);
                clauses.insert(c0, Relevance::DEFAULT);
                clauses.insert(c1, Relevance::DEFAULT);
                clauses.insert(c2, Relevance::DEFAULT);
            }
        }
        pangine.reference_map(&clauses)
    }
}

#[derive(Clone)]
struct DiscoveredMotif {
    id: usize,
    key: MotifKey,
    label: ConceptId,
    concept: ConceptId,
    graph_support: usize,
    total_occurrences: usize,
    outcome_support: BTreeMap<ConceptId, usize>,
    bic_score: f64,
}

#[derive(Clone)]
struct MotifLibrary {
    motifs: Vec<DiscoveredMotif>,
    config: ChunkConfig,
}

#[derive(Clone)]
struct HierarchicalGroup {
    target_relation: String,
    library: MotifLibrary,
    schemas: MemorySchemas,
    chunked_sources: Vec<(ConceptId, QuestionSource)>,
}

/// Disposable hierarchical motif chunking index for one mutable Percept memory.
#[derive(Clone)]
pub(super) struct HierarchicalMemory {
    config: ChunkConfig,
    target_relations: Option<BTreeSet<String>>,
    groups: BTreeMap<OutputSignature, HierarchicalGroup>,
}

impl HierarchicalMemory {
    pub(super) fn config(&self) -> ChunkConfig {
        self.config
    }

    pub(super) fn target_relations(&self) -> Option<&BTreeSet<String>> {
        self.target_relations.as_ref()
    }

    pub(super) fn schema_views(&self) -> Vec<ConceptSchemaView> {
        let mut views = Vec::new();
        for group in self.groups.values() {
            views.extend(group.schemas.views());
        }
        views
    }

    pub(super) fn motif_views(&self) -> Vec<MotifView> {
        let mut views = Vec::new();
        for group in self.groups.values() {
            for motif in &group.library.motifs {
                views.push(MotifView {
                    label: motif.label.clone(),
                    concept: motif.concept.clone(),
                    target_relation: group.target_relation.clone(),
                    graph_support: motif.graph_support,
                    total_occurrences: motif.total_occurrences,
                    outcome_support: motif.outcome_support.clone(),
                    bic_score: motif.bic_score,
                });
            }
        }
        views
    }
}

struct PremiseGraph {
    member_entities: BTreeSet<String>,
    attrs: BTreeMap<String, EntityAttrs>,
    /// Adjacent raw edges for motif contact checks (undirected view).
    adj_undirected: BTreeMap<String, BTreeSet<String>>,
    /// Incident edges used to construct 1-hop stars and bonded pairs.
    incident: BTreeMap<String, Vec<(Option<EdgeDir>, String, String)>>,
    /// Distinct undirected or directed pairs `(u, rel, v)` for 2-center motifs.
    edge_list: Vec<(String, String, String)>,
}

fn parse_premise_graph(premise: &[Vec<McsAtom>], anchors: &[String], directed_edges: bool) -> PremiseGraph {
    let anchor_set: BTreeSet<&str> = anchors.iter().map(String::as_str).collect();
    let mut all_entities = BTreeSet::new();
    for clause in premise {
        for atom in clause {
            if let McsAtom::Entity(name) = atom {
                all_entities.insert(name.clone());
            }
        }
    }
    let mut member_entities: BTreeSet<String> = all_entities.iter().filter(|name| !anchor_set.contains(name.as_str())).cloned().collect();
    if member_entities.is_empty() {
        member_entities = all_entities;
    }

    let mut attrs = BTreeMap::<String, EntityAttrs>::new();
    let mut adj_undirected = BTreeMap::<String, BTreeSet<String>>::new();
    let mut incident = BTreeMap::<String, Vec<(Option<EdgeDir>, String, String)>>::new();
    let mut edge_list = Vec::new();

    for clause in premise {
        let [first, McsAtom::Vocab(rel), third] = clause.as_slice() else {
            continue;
        };
        match (first, third) {
            (McsAtom::Entity(ent), McsAtom::Vocab(val)) if member_entities.contains(ent) => {
                attrs.entry(ent.clone()).or_default().push((rel.clone(), val.clone()));
            }
            (McsAtom::Entity(u), McsAtom::Entity(v)) if u != v && member_entities.contains(u) && member_entities.contains(v) => {
                adj_undirected.entry(u.clone()).or_default().insert(v.clone());
                adj_undirected.entry(v.clone()).or_default().insert(u.clone());
                if directed_edges {
                    incident.entry(u.clone()).or_default().push((Some(EdgeDir::Out), rel.clone(), v.clone()));
                    incident.entry(v.clone()).or_default().push((Some(EdgeDir::In), rel.clone(), u.clone()));
                } else {
                    incident.entry(u.clone()).or_default().push((None, rel.clone(), v.clone()));
                    incident.entry(v.clone()).or_default().push((None, rel.clone(), u.clone()));
                }
                edge_list.push((u.clone(), rel.clone(), v.clone()));
            }
            _ => {}
        }
    }

    for list in attrs.values_mut() {
        list.sort();
    }
    edge_list.sort();
    edge_list.dedup();

    PremiseGraph { member_entities, attrs, adj_undirected, incident, edge_list }
}

fn extract_motif_occurrences(graph: &PremiseGraph, include_pairs: bool) -> BTreeMap<MotifKey, Vec<BTreeSet<String>>> {
    let mut stars = BTreeMap::<String, (String, BTreeSet<String>)>::new();
    let mut occurrences = BTreeMap::<MotifKey, Vec<BTreeSet<String>>>::new();

    for entity in &graph.member_entities {
        let center_attrs = graph.attrs.get(entity).cloned().unwrap_or_default();
        let mut branches = Vec::new();
        let mut covered = BTreeSet::from([entity.clone()]);
        if let Some(edges) = graph.incident.get(entity) {
            for (dir, rel, neighbor) in edges {
                let neighbor_attrs = graph.attrs.get(neighbor).cloned().unwrap_or_default();
                branches.push((*dir, rel.clone(), neighbor_attrs));
                covered.insert(neighbor.clone());
            }
        }
        branches.sort();
        if center_attrs.is_empty() && branches.is_empty() {
            continue;
        }
        let key = MotifKey::Star { attrs: center_attrs, branches };
        let label = key.short_label();
        occurrences.entry(key).or_default().push(covered.clone());
        stars.insert(entity.clone(), (label, covered));
    }

    if include_pairs {
        for (u, rel, v) in &graph.edge_list {
            let (Some((u_label, u_cov)), Some((v_label, v_cov))) = (stars.get(u), stars.get(v)) else {
                continue;
            };
            let (left_star, right_star) = if u_label <= v_label { (u_label.clone(), v_label.clone()) } else { (v_label.clone(), u_label.clone()) };
            let mut covered = u_cov.clone();
            covered.extend(v_cov.iter().cloned());
            let key = MotifKey::BondedPair { left_star, rel: rel.clone(), right_star };
            occurrences.entry(key).or_default().push(covered);
        }
    }

    occurrences
}

fn multiclass_entropy_bits(counts: impl Iterator<Item = usize>, total: usize) -> f64 {
    if total == 0 {
        return 0.0;
    }
    let n = total as f64;
    let mut h = 0.0;
    for count in counts {
        if count > 0 {
            let p = count as f64 / n;
            h -= p * p.log2();
        }
    }
    h
}

fn size_tier(entity_count: usize) -> &'static str {
    match entity_count {
        0..=11 => "sz-small",
        12..=17 => "sz-med",
        18..=23 => "sz-large",
        _ => "sz-xlarge",
    }
}

fn multiplicity_bucket(count: usize) -> &'static str {
    match count {
        1 => "c1",
        2 => "c2",
        3..=5 => "c3-5",
        _ => "c6plus",
    }
}

impl MotifLibrary {
    fn reexpress_premise(&self, root_entity: &str, premise: &[Vec<McsAtom>], anchors: &[String]) -> Vec<Vec<McsAtom>> {
        let graph = parse_premise_graph(premise, anchors, self.config.directed_edges);
        let occs = extract_motif_occurrences(&graph, self.config.include_pairs);

        let mut present: Vec<(usize, usize, BTreeSet<String>)> = Vec::new();
        for motif in &self.motifs {
            if let Some(insts) = occs.get(&motif.key) {
                let mut covered_union = BTreeSet::new();
                for set in insts {
                    covered_union.extend(set.iter().cloned());
                }
                present.push((motif.id, insts.len(), covered_union));
            }
        }

        let mut clauses = Vec::new();
        clauses.push(vec![
            McsAtom::Entity(root_entity.to_owned()),
            McsAtom::Vocab("size".to_owned()),
            McsAtom::Vocab(size_tier(graph.member_entities.len()).to_owned()),
        ]);

        for &(mid, count, _) in &present {
            let inst = format!("{root_entity}__M{mid}");
            clauses.push(vec![McsAtom::Entity(root_entity.to_owned()), McsAtom::Vocab("has".to_owned()), McsAtom::Entity(inst.clone())]);
            clauses.push(vec![McsAtom::Entity(inst.clone()), McsAtom::Vocab("motif".to_owned()), McsAtom::Vocab(format!("M{mid}"))]);
            clauses.push(vec![McsAtom::Entity(inst), McsAtom::Vocab("mult".to_owned()), McsAtom::Vocab(multiplicity_bucket(count).to_owned())]);
        }

        let mut edge_count = 0_usize;
        'pairs: for i in 0..present.len() {
            for j in (i + 1)..present.len() {
                if edge_count >= MAX_MOTIF_CONTACT_EDGES {
                    break 'pairs;
                }
                let (mi, _, ref ents_i) = present[i];
                let (mj, _, ref ents_j) = present[j];
                let overlaps = ents_i.iter().any(|ent| ents_j.contains(ent));
                let bonded =
                    !overlaps && ents_i.iter().any(|ent| graph.adj_undirected.get(ent).is_some_and(|neighbors| neighbors.iter().any(|nb| ents_j.contains(nb))));
                if overlaps || bonded {
                    let rel = if overlaps { "overlaps" } else { "bonded-to" };
                    clauses.push(vec![
                        McsAtom::Entity(format!("{root_entity}__M{mi}")),
                        McsAtom::Vocab(rel.to_owned()),
                        McsAtom::Entity(format!("{root_entity}__M{mj}")),
                    ]);
                    edge_count += 1;
                }
            }
        }

        clauses.sort();
        clauses.dedup();
        clauses
    }
}

impl Pangine {
    /// Explicitly induces a two-pass self-similar BIC hierarchical motif chunking
    /// index for `percept`, optionally scoped to `target_relations` (pass an
    /// empty slice to inspect all discovered output signatures).
    ///
    /// Concrete remembered experiences are never modified. When a subsequent
    /// `@~` query matches one of the chunked output signatures, Pangine
    /// re-expresses the query into Pass-1 motifs and answers via Pass-3 motif
    /// schemas and tethered motif `M4` matching, returning full provenance back
    /// to each original concrete experience.
    pub fn consolidate_hierarchical(&mut self, percept: &ConceptId, target_relations: &[ConceptId], config: ChunkConfig) -> Option<HierarchicalSummary> {
        let target_names = if target_relations.is_empty() { None } else { Some(self.validate_target_relations(target_relations)?) };
        self.consolidate_hierarchical_with_names(percept, target_names, config)
    }

    pub(super) fn consolidate_hierarchical_with_names(
        &mut self,
        percept: &ConceptId,
        target_names: Option<BTreeSet<String>>,
        config: ChunkConfig,
    ) -> Option<HierarchicalSummary> {
        if !self.is_mutable_percept(percept) {
            return None;
        }
        let ordered_sources = self.canonical_consolidation_sources(percept, true);
        let concrete_experiences = ordered_sources.len();
        let signatures = self.discover_target_signatures(&ordered_sources, target_names.as_ref());

        let mut groups = BTreeMap::new();
        let mut motifs_discovered = 0_usize;
        let mut level1_schemas = 0_usize;
        let mut level2_schemas = 0_usize;

        for signature in signatures {
            // Hierarchical motif chunking targets single-anchor vocabulary-output
            // classification/action groups (e.g. `<m>->[class]->[pos]`).
            if signature.entity_output || signature.anchor_positions.len() != 1 {
                continue;
            }
            let Some(group) = self.induce_hierarchical_group(&signature, &ordered_sources, config) else {
                continue;
            };
            motifs_discovered += group.library.motifs.len();
            if let Some(schema_group) = group.schemas.groups.get(&signature) {
                level1_schemas += schema_group.level1.len();
                level2_schemas += schema_group.level2.len();
            }
            groups.insert(signature, group);
        }

        let output_groups = groups.len();
        if output_groups == 0 {
            self.percept_hierarchical.remove(&percept.index());
        } else {
            self.percept_hierarchical.insert(percept.index(), HierarchicalMemory { config, target_relations: target_names, groups });
        }

        Some(HierarchicalSummary { motifs_discovered, level1_schemas, level2_schemas, concrete_experiences, output_groups })
    }

    /// Returns the Pass-1 BIC-discovered Motif Concepts cached for `percept`,
    /// or an empty vector when hierarchical chunking is not active.
    pub fn motifs(&self, percept: &ConceptId) -> Vec<MotifView> {
        if !self.is_mutable_percept(percept) {
            return Vec::new();
        }
        self.percept_hierarchical.get(&percept.index()).map_or_else(Vec::new, HierarchicalMemory::motif_views)
    }

    fn induce_hierarchical_group(
        &mut self,
        signature: &OutputSignature,
        sources: &[(String, QuestionSource, usize)],
        config: ChunkConfig,
    ) -> Option<HierarchicalGroup> {
        // Collect all concrete cases for this signature.
        let mut raw_cases = Vec::new();
        for (_, source, weight) in sources {
            for case in self.extract_cases_for_signature(source, *weight, signature) {
                raw_cases.push(case);
            }
        }
        let total_graphs = raw_cases.len();
        if total_graphs < config.min_graph_support.max(2) || config.max_motifs == 0 {
            return None;
        }

        // Pass 1: Purely additive motif counting across training cases.
        let mut total_outcomes = BTreeMap::<ConceptId, usize>::new();
        let mut motif_stats = BTreeMap::<MotifKey, (usize, usize, BTreeMap<ConceptId, usize>)>::new();
        for case in &raw_cases {
            *total_outcomes.entry(case.raw_output.clone()).or_insert(0) += 1;
            let anchor_names = case.anchors.iter().map(|(name, _)| name.clone()).collect::<Vec<_>>();
            let graph = parse_premise_graph(&case.premise, &anchor_names, config.directed_edges);
            let occs = extract_motif_occurrences(&graph, config.include_pairs);
            for (key, insts) in occs {
                let entry = motif_stats.entry(key).or_insert_with(|| (0, 0, BTreeMap::new()));
                entry.0 += 1;
                entry.1 += insts.len();
                *entry.2.entry(case.raw_output.clone()).or_insert(0) += 1;
            }
        }

        let num_classes = total_outcomes.len();
        if num_classes < 2 {
            return None;
        }
        let base_h = multiclass_entropy_bits(total_outcomes.values().copied(), total_graphs);
        let bic_penalty = 0.5 * ((num_classes - 1) as f64) * (total_graphs as f64).max(2.0).log2();

        let mut scored = Vec::new();
        for (key, (graph_count, total_occ, outcome_counts)) in motif_stats {
            if graph_count < config.min_graph_support || graph_count >= total_graphs {
                continue;
            }
            let absent_count = total_graphs - graph_count;
            let h_present = multiclass_entropy_bits(outcome_counts.values().copied(), graph_count);
            let h_absent = multiclass_entropy_bits(
                total_outcomes.iter().map(|(outcome, &total)| total.saturating_sub(outcome_counts.get(outcome).copied().unwrap_or(0))),
                absent_count,
            );
            let cond_h = (graph_count as f64 / total_graphs as f64) * h_present + (absent_count as f64 / total_graphs as f64) * h_absent;
            let mi_bits = (base_h - cond_h).max(0.0) * (total_graphs as f64);
            let bic_score = mi_bits - bic_penalty;
            if bic_score <= 0.0 {
                continue;
            }
            scored.push((bic_score, key, graph_count, total_occ, outcome_counts));
        }

        scored.sort_by(|left, right| right.0.total_cmp(&left.0).then_with(|| left.1.cmp(&right.1)));

        let mut motifs = Vec::new();
        for (bic_score, key, graph_support, total_occurrences, outcome_support) in scored {
            if motifs.len() >= config.max_motifs {
                break;
            }
            let Some(concept) = key.intern_concept(self) else {
                continue;
            };
            let id = motifs.len();
            let label = self.reference_name(&format!("M{id}"));
            motifs.push(DiscoveredMotif { id, key, label, concept, graph_support, total_occurrences, outcome_support, bic_score });
        }
        if motifs.is_empty() {
            return None;
        }

        let library = MotifLibrary { motifs, config };

        // Pass 2: Deterministically re-express each concrete experience into a
        // compact motif-level Concept, keeping its original concrete `QuestionSource`.
        let mut chunked_cases = Vec::with_capacity(raw_cases.len());
        let mut chunked_sources = Vec::with_capacity(raw_cases.len());
        for case in &raw_cases {
            let root = &case.anchors[0].0;
            let anchor_names = vec![root.clone()];
            let motif_premise = library.reexpress_premise(root, &case.premise, &anchor_names);
            let Some(chunked_concept) = self.build_chunked_experience_concept(&motif_premise, signature, &case.anchors[0].1, &case.raw_output) else {
                continue;
            };
            let extracted = self.extract_cases_for_signature_from_concept(&chunked_concept, &case.source, case.weight, signature);
            chunked_cases.extend(extracted);
            chunked_sources.push((chunked_concept, case.source.clone()));
        }

        // Pass 3: Run Pangine's standard BIC Level-1/Level-2 consolidation over
        // the tiny motif graphs with full tethered provenance back to concrete sources.
        let target_group = self.induce_target_group_from_cases(signature, chunked_cases);
        let mut schemas = MemorySchemas::default();
        schemas.groups.insert(signature.clone(), target_group);

        let target_relation = signature.fixed_vocab.first().map_or_else(String::new, |(_, name)| name.clone());
        Some(HierarchicalGroup { target_relation, library, schemas, chunked_sources })
    }

    fn build_chunked_experience_concept(
        &mut self,
        motif_premise: &[Vec<McsAtom>],
        signature: &OutputSignature,
        anchor_id: &ConceptId,
        output_id: &ConceptId,
    ) -> Option<ConceptId> {
        let mut clauses = ConceptMap::new();
        for clause in motif_premise {
            let components = clause
                .iter()
                .map(|atom| match atom {
                    McsAtom::Entity(name) => Some(self.reference_entity(name)),
                    McsAtom::Vocab(name) => Some(self.reference_name(name)),
                    McsAtom::EntityVar(_) | McsAtom::VocabVar(_) => None,
                })
                .collect::<Option<Vec<_>>>()?;
            clauses.insert(self.reference_ordered(components), Relevance::DEFAULT);
        }

        // Reconstruct the exact target output clause anchored at `anchor_id`.
        let mut out_components = Vec::with_capacity(signature.width);
        for pos in 0..signature.width {
            if pos == signature.out_pos {
                out_components.push(output_id.clone());
            } else if signature.anchor_positions.contains(&pos) {
                out_components.push(anchor_id.clone());
            } else if let Some((_, vocab)) = signature.fixed_vocab.iter().find(|(p, _)| *p == pos) {
                out_components.push(self.reference_name(vocab));
            } else {
                return None;
            }
        }
        clauses.insert(self.reference_ordered(out_components), Relevance::DEFAULT);
        self.reference_map(&clauses)
    }

    /// Runs hierarchical motif-level matching (Pass-2 query re-expression +
    /// Pass-3 schemas + tethered motif `M4` partial matching) for any Percept
    /// with an active hierarchical chunk index matching `question`.
    pub(super) fn hierarchical_completions(
        &mut self,
        percepts: &[ConceptId],
        question: &ConceptId,
        exact_sources: &BTreeSet<QuestionSource>,
    ) -> Option<(Vec<Completion>, BTreeSet<ConceptId>)> {
        let query = self.extract_anchored_query(question)?;
        if query.anchor_entities.len() != 1 {
            return None;
        }
        let step_budget = self.partial_step_budget();
        let mut covered_percepts = BTreeSet::new();
        let mut completions = Vec::new();

        for percept in percepts {
            let Some(hier) = self.percept_hierarchical.get(&percept.index()).cloned() else {
                continue;
            };
            let mut sig = query.signature.clone();
            sig.entity_output = false;
            let Some(group) = hier.groups.get(&sig) else {
                continue;
            };

            let chunked_query = self.reexpress_anchored_query(&query, &group.library);
            let total_q_rels = chunked_query.premise_clauses.iter().filter(|clause| is_binary_rel_clause(clause)).count();
            let (schema_rows, exact_full_l1) =
                self.match_memory_schemas_to_query(&group.schemas, &chunked_query, question, exact_sources, total_q_rels, step_budget);
            let merged = if exact_full_l1 {
                schema_rows
            } else {
                let m4_rows = self.partial_entity_completions_from_pairs(&chunked_query, question, &group.chunked_sources, true);
                if schema_rows.is_empty() {
                    m4_rows
                } else if m4_rows.is_empty() {
                    schema_rows
                } else {
                    merge_finest_completions_by_source(schema_rows, m4_rows, exact_sources)
                }
            };

            covered_percepts.insert(percept.clone());
            completions.extend(merged);
        }

        Some((completions, covered_percepts))
    }

    fn reexpress_anchored_query(&mut self, query: &AnchoredQuery, library: &MotifLibrary) -> AnchoredQuery {
        let root = &query.anchor_entities[0].0;
        let anchor_names = vec![root.clone()];
        let premise_clauses = library.reexpress_premise(root, &query.premise_clauses, &anchor_names);

        let mut entity_by_key = BTreeMap::new();
        let mut vocab_by_key = BTreeMap::new();
        for (name, id) in &query.anchor_entities {
            entity_by_key.insert(name.clone(), id.clone());
        }
        for (_, vocab) in &query.signature.fixed_vocab {
            vocab_by_key.insert(vocab.clone(), self.reference_name(vocab));
        }
        for clause in &premise_clauses {
            for atom in clause {
                match atom {
                    McsAtom::Entity(name) => {
                        entity_by_key.entry(name.clone()).or_insert_with(|| self.reference_entity(name));
                    }
                    McsAtom::Vocab(name) => {
                        vocab_by_key.entry(name.clone()).or_insert_with(|| self.reference_name(name));
                    }
                    McsAtom::EntityVar(_) | McsAtom::VocabVar(_) => {}
                }
            }
        }

        AnchoredQuery {
            output_percept: query.output_percept.clone(),
            signature: query.signature.clone(),
            anchor_entities: query.anchor_entities.clone(),
            premise_clauses,
            entity_by_key,
            vocab_by_key,
        }
    }
}

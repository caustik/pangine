//! The generalized level of a graded question: one remembered experience that
//! matches the question's shape while some of its names differ.

use super::{
    completion::{join_source_route_relations, question_clauses},
    Completion, CompletionAlignment, CompletionEvidence, CompletionGrade, CompletionRoute, ConceptId, ConceptKind, ConceptMap, Pangine, ProjectionAssignment,
    QuestionSnapshot, QuestionSource,
};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

/// One renamable name occurrence: the hidden blank that replaced it and the
/// question name it replaced.
struct NameOccurrence {
    blank: ConceptId,
    name: ConceptId,
}

/// The generalized rows found across remembered experiences together with any
/// experiences skipped because their alignment search exceeded the step budget.
pub(super) struct GeneralizedCompletions {
    pub(super) completions: Vec<Completion>,
    pub(super) skipped_sources: BTreeSet<ConceptId>,
}

struct ClauseCandidate {
    evidence: CompletionEvidence,
    part_id: usize,
    differing: usize,
    any_differed: bool,
    agreeing: bool,
    name_bindings: Vec<(usize, ConceptId)>,
    output_bindings: Vec<(usize, ConceptId)>,
    routes: BTreeSet<CompletionRoute>,
}

struct MatchedRow {
    candidates_by_clause: Vec<usize>,
    routes: BTreeSet<CompletionRoute>,
}

struct AlignmentPlan<'a> {
    candidates: &'a [Vec<ClauseCandidate>],
    order: &'a [usize],
    suffix_min_differing: &'a [usize],
    suffix_can_agree: &'a [bool],
    is_entity: &'a [bool],
    budget: usize,
}

#[derive(Clone, Copy, Default)]
struct SearchState {
    depth: usize,
    differing: usize,
    split_values: usize,
    any_differed: bool,
    agreeing: bool,
}

struct AlignmentSearch<'a> {
    plan: &'a AlignmentPlan<'a>,
    used_parts: Vec<bool>,
    name_counts: Vec<Vec<(ConceptId, usize)>>,
    entity_forward: Vec<Option<(ConceptId, usize)>>,
    entity_reverse: BTreeMap<ConceptId, (usize, usize)>,
    assigned_outputs: Vec<Option<ConceptId>>,
    chosen_by_clause: Vec<usize>,
    best_distance: Option<usize>,
    best_rows: Vec<MatchedRow>,
    steps: usize,
    budget_exceeded: bool,
}

impl<'a> AlignmentSearch<'a> {
    fn new(plan: &'a AlignmentPlan<'a>, part_count: usize, name_count: usize, output_count: usize) -> Self {
        Self {
            plan,
            used_parts: vec![false; part_count],
            name_counts: vec![Vec::new(); name_count],
            entity_forward: vec![None; name_count],
            entity_reverse: BTreeMap::new(),
            assigned_outputs: vec![None; output_count],
            chosen_by_clause: vec![0; plan.candidates.len()],
            best_distance: None,
            best_rows: Vec::new(),
            steps: 0,
            budget_exceeded: false,
        }
    }

    fn run(&mut self) {
        let initial_routes = BTreeSet::from([CompletionRoute::default()]);
        let base_min = self.plan.suffix_min_differing[0];
        // Iterative deepening over small slack above `base_min` finds tight
        // graph alignments immediately instead of wasting budget inside high-
        // split branches of a wrong root choice.
        const ITERATIVE_SLACKS: usize = 4;
        for slack in 0..=ITERATIVE_SLACKS {
            if self.run_pass(Some(base_min.saturating_add(slack)), &initial_routes) {
                return;
            }
        }
        // Fall back to unbounded branch-and-bound when the closest alignment
        // exceeds the small iterative slack window.
        self.run_pass(None, &initial_routes);
    }

    fn run_pass(&mut self, limit: Option<usize>, initial_routes: &BTreeSet<CompletionRoute>) -> bool {
        self.best_distance = limit;
        self.best_rows.clear();
        let mut found_exact = false;
        self.dfs(SearchState::default(), initial_routes, &mut found_exact);
        if self.budget_exceeded || found_exact {
            self.best_distance = None;
            self.best_rows.clear();
            return true;
        }
        !self.best_rows.is_empty()
    }

    fn dfs(&mut self, state: SearchState, current_routes: &BTreeSet<CompletionRoute>, found_exact: &mut bool) {
        if self.budget_exceeded || *found_exact {
            return;
        }
        if state.depth == self.plan.order.len() {
            if !state.agreeing {
                return;
            }
            let distance = state.differing + state.split_values;
            if distance == 0 && !state.any_differed {
                *found_exact = true;
                self.best_distance = None;
                self.best_rows.clear();
                return;
            }
            match self.best_distance {
                Some(best) if distance > best => return,
                Some(best) if distance == best => {
                    self.best_rows.push(MatchedRow { candidates_by_clause: self.chosen_by_clause.clone(), routes: current_routes.clone() });
                }
                _ => {
                    self.best_distance = Some(distance);
                    self.best_rows.clear();
                    self.best_rows.push(MatchedRow { candidates_by_clause: self.chosen_by_clause.clone(), routes: current_routes.clone() });
                }
            }
            return;
        }

        if self.steps >= self.plan.budget {
            self.budget_exceeded = true;
            return;
        }
        self.steps += 1;

        let clause_index = self.plan.order[state.depth];
        let clause_candidates = &self.plan.candidates[clause_index];
        let suffix_min = self.plan.suffix_min_differing[state.depth + 1];
        let suffix_agree = self.plan.suffix_can_agree[state.depth + 1];

        // Try candidates that avoid splitting already-bound question names
        // first so `best_distance` tightens immediately on connected graphs.
        let mut ranked = Vec::with_capacity(clause_candidates.len());
        for (candidate_index, candidate) in clause_candidates.iter().enumerate() {
            if self.used_parts[candidate.part_id] {
                continue;
            }
            if !state.agreeing && !candidate.agreeing && !suffix_agree {
                continue;
            }
            if self.best_distance.is_some_and(|best| state.differing + candidate.differing + state.split_values + suffix_min > best) {
                continue;
            }
            if candidate.output_bindings.iter().any(|(output_index, value)| self.assigned_outputs[*output_index].as_ref().is_some_and(|bound| bound != value)) {
                continue;
            }
            if !self.can_bind_entities(&candidate.name_bindings) {
                continue;
            }
            let est_split = self.estimated_split_delta(&candidate.name_bindings);
            ranked.push((candidate.differing + est_split, !candidate.agreeing, candidate_index));
        }
        if ranked.len() > 1 {
            ranked.sort_unstable();
        }

        for (_, _, candidate_index) in ranked {
            if self.budget_exceeded || *found_exact {
                return;
            }
            let candidate = &clause_candidates[candidate_index];
            let next_routes = join_source_route_relations(current_routes, &candidate.routes);
            if next_routes.is_empty() {
                continue;
            }

            let split_delta = self.push_name_bindings(&candidate.name_bindings);
            let next = SearchState {
                depth: state.depth + 1,
                differing: state.differing + candidate.differing,
                split_values: state.split_values + split_delta,
                any_differed: state.any_differed || candidate.any_differed,
                agreeing: state.agreeing || candidate.agreeing,
            };
            let pruned = (!next.agreeing && !suffix_agree) || self.best_distance.is_some_and(|best| next.differing + next.split_values + suffix_min > best);

            if !pruned {
                self.used_parts[candidate.part_id] = true;
                let mut set_outputs = Vec::new();
                for (output_index, value) in &candidate.output_bindings {
                    if self.assigned_outputs[*output_index].is_none() {
                        self.assigned_outputs[*output_index] = Some(value.clone());
                        set_outputs.push(*output_index);
                    }
                }
                self.chosen_by_clause[clause_index] = candidate_index;
                self.dfs(next, &next_routes, found_exact);
                for output_index in set_outputs {
                    self.assigned_outputs[output_index] = None;
                }
                self.used_parts[candidate.part_id] = false;
            }
            self.pop_name_bindings(&candidate.name_bindings);
        }
    }

    // Intra-clause entity consistency is pre-checked when candidates are built,
    // so checking against the active forward and reverse maps enforces a strict
    // 1-to-1 entity bijection across the whole alignment.
    fn can_bind_entities(&self, bindings: &[(usize, ConceptId)]) -> bool {
        for (name_id, value) in bindings {
            if !self.plan.is_entity[*name_id] {
                continue;
            }
            if let Some((existing, _)) = &self.entity_forward[*name_id] {
                if existing != value {
                    return false;
                }
            }
            if let Some(&(owner, _)) = self.entity_reverse.get(value) {
                if owner != *name_id {
                    return false;
                }
            }
        }
        true
    }

    fn estimated_split_delta(&self, bindings: &[(usize, ConceptId)]) -> usize {
        bindings
            .iter()
            .filter(|(name_id, value)| {
                if self.plan.is_entity[*name_id] {
                    return false;
                }
                let seen = &self.name_counts[*name_id];
                !seen.is_empty() && !seen.iter().any(|(existing, _)| existing == value)
            })
            .count()
    }

    fn push_name_bindings(&mut self, bindings: &[(usize, ConceptId)]) -> usize {
        let mut split_delta = 0;
        for (name_id, value) in bindings {
            if self.plan.is_entity[*name_id] {
                match &mut self.entity_forward[*name_id] {
                    Some((_, count)) => *count += 1,
                    slot => *slot = Some((value.clone(), 1)),
                }
                self.entity_reverse.entry(value.clone()).and_modify(|(_, count)| *count += 1).or_insert((*name_id, 1));
                continue;
            }
            let counts = &mut self.name_counts[*name_id];
            if let Some((_, count)) = counts.iter_mut().find(|(existing, _)| existing == value) {
                *count += 1;
            } else {
                if !counts.is_empty() {
                    split_delta += 1;
                }
                counts.push((value.clone(), 1));
            }
        }
        split_delta
    }

    fn pop_name_bindings(&mut self, bindings: &[(usize, ConceptId)]) {
        for (name_id, value) in bindings.iter().rev() {
            if self.plan.is_entity[*name_id] {
                if let Some((_, count)) = &mut self.entity_forward[*name_id] {
                    *count -= 1;
                    if *count == 0 {
                        self.entity_forward[*name_id] = None;
                    }
                }
                if let Some((_, count)) = self.entity_reverse.get_mut(value) {
                    *count -= 1;
                    if *count == 0 {
                        self.entity_reverse.remove(value);
                    }
                }
                continue;
            }
            let counts = &mut self.name_counts[*name_id];
            if let Some(position) = counts.iter().position(|(existing, _)| existing == value) {
                counts[position].1 -= 1;
                if counts[position].1 == 0 {
                    counts.swap_remove(position);
                }
            }
        }
    }
}

impl Pangine {
    /// Returns the generalized completions of `question`.
    ///
    /// Every vocabulary name and entity that fills an ordered position in the
    /// question becomes its own hidden blank, and each remembered experience is
    /// searched alone against that opened shape with bounded backtracking
    /// branch-and-bound, requiring every clause to match a distinct part of the
    /// experience. Question entities bind strictly 1-to-1 to case entities at
    /// zero distance; question vocabulary names never bind to case entities and
    /// count each differing occurrence plus each split value. An experience
    /// enters only at its smallest distance, never when it already matches
    /// literally, and only when it agrees with the question on at least one
    /// occurrence. Answer values map unambiguously aligned case values back
    /// into the question's terms, including inside structured Concepts.
    pub(super) fn generalized_completions(
        &mut self,
        question: &ConceptId,
        snapshot: impl FnOnce(&mut Self, &ConceptId) -> QuestionSnapshot,
    ) -> Option<GeneralizedCompletions> {
        let mut outputs = BTreeSet::new();
        self.collect_output_percepts(question, &mut outputs);
        let mut occurrences = Vec::new();
        let opened = self.open_ordered_names(question, false, &outputs, &mut occurrences, &mut 0)?;
        if occurrences.is_empty() {
            return Some(GeneralizedCompletions { completions: Vec::new(), skipped_sources: BTreeSet::new() });
        }

        let mut experiences = BTreeMap::<QuestionSource, QuestionSnapshot>::new();
        for (key, routes) in snapshot(self, &opened) {
            experiences.entry(key.0.clone()).or_default().insert(key, routes);
        }

        let clauses = question_clauses(&opened);
        let shared_percepts = self.shared_clause_percepts(&clauses);
        let output_list = outputs.iter().cloned().collect::<Vec<_>>();
        let output_ids = output_list.iter().enumerate().map(|(index, percept)| (percept.clone(), index)).collect::<BTreeMap<_, _>>();

        let mut distinct_names = Vec::new();
        let mut is_entity = Vec::new();
        let mut name_ids = BTreeMap::new();
        let mut occurrence_by_blank = BTreeMap::new();
        for occurrence in &occurrences {
            let name_id = *name_ids.entry(occurrence.name.clone()).or_insert_with(|| {
                let id = distinct_names.len();
                is_entity.push(matches!(occurrence.name.0.kind, ConceptKind::Entity(_)));
                distinct_names.push(occurrence.name.clone());
                id
            });
            occurrence_by_blank.insert(occurrence.blank.clone(), name_id);
        }

        let mut clause_occurrences = Vec::with_capacity(clauses.len());
        let mut clause_outputs = Vec::with_capacity(clauses.len());
        let mut clause_name_sets = Vec::with_capacity(clauses.len());
        let mut clause_output_sets = Vec::with_capacity(clauses.len());
        let mut clause_spellings = Vec::with_capacity(clauses.len());
        for clause in &clauses {
            let mut percepts = BTreeSet::new();
            self.collect_output_percepts(clause, &mut percepts);
            let mut occs = Vec::new();
            let mut outs = Vec::new();
            let mut names = BTreeSet::new();
            let mut out_set = BTreeSet::new();
            for percept in percepts {
                if let Some(&name_id) = occurrence_by_blank.get(&percept) {
                    occs.push((percept, name_id));
                    names.insert(name_id);
                } else if let Some(&output_id) = output_ids.get(&percept) {
                    outs.push((percept, output_id));
                    out_set.insert(output_id);
                }
            }
            clause_occurrences.push(occs);
            clause_outputs.push(outs);
            clause_name_sets.push(names);
            clause_output_sets.push(out_set);
            clause_spellings.push(self.format_concept(clause, false));
        }

        // Connectivity degree per clause in the question's shared-name/output
        // graph breaks ties when choosing the initial anchor clause.
        let clause_degrees = (0..clauses.len())
            .map(|index| {
                (0..clauses.len())
                    .filter(|&other| {
                        other != index
                            && (!clause_name_sets[index].is_disjoint(&clause_name_sets[other])
                                || !clause_output_sets[index].is_disjoint(&clause_output_sets[other]))
                    })
                    .count()
            })
            .collect::<Vec<_>>();

        let budget = self.generalization_step_budget;
        let mut completions = Vec::new();
        let mut skipped_sources = BTreeSet::new();

        for (source, experience) in experiences {
            let mut part_ids = BTreeMap::<ConceptId, usize>::new();
            let mut candidates_by_clause = Vec::with_capacity(clauses.len());
            let mut any_empty = false;
            let mut any_can_agree = false;

            for (clause_index, clause) in clauses.iter().enumerate() {
                let mut candidates = Vec::new();
                for fragment in self.clause_evidence(clause, &experience, &shared_percepts) {
                    let Some(name_bindings) = clause_occurrences[clause_index]
                        .iter()
                        .map(|(blank, name_id)| Some((*name_id, fragment.binding(blank)?.clone())))
                        .collect::<Option<Vec<_>>>()
                    else {
                        continue;
                    };
                    let Some(output_bindings) = clause_outputs[clause_index]
                        .iter()
                        .map(|(output, output_id)| Some((*output_id, fragment.binding(output)?.clone())))
                        .collect::<Option<Vec<_>>>()
                    else {
                        continue;
                    };

                    let mut differing = 0;
                    let mut any_differed = false;
                    let mut agreeing = false;
                    let mut clause_entity_forward = Vec::<(usize, &ConceptId)>::new();
                    let mut valid_kinds_and_entities = true;
                    for (name_id, bound) in &name_bindings {
                        let bound_is_entity = matches!(bound.0.kind, ConceptKind::Entity(_));
                        if is_entity[*name_id] != bound_is_entity {
                            valid_kinds_and_entities = false;
                            break;
                        }
                        if bound_is_entity {
                            if clause_entity_forward.iter().any(|(seen_id, seen_value)| (*seen_id == *name_id) != (*seen_value == bound)) {
                                valid_kinds_and_entities = false;
                                break;
                            }
                            clause_entity_forward.push((*name_id, bound));
                        }
                        if bound == &distinct_names[*name_id] {
                            agreeing = true;
                        } else {
                            any_differed = true;
                            if !bound_is_entity {
                                differing += 1;
                            }
                        }
                    }
                    if !valid_kinds_and_entities {
                        continue;
                    }
                    any_can_agree |= agreeing;

                    let next_part_id = part_ids.len();
                    let part_id = *part_ids.entry(fragment.matched().clone()).or_insert(next_part_id);
                    let routes = fragment.source_route_products().cloned().collect::<BTreeSet<_>>();
                    // Sort deterministically by canonical spelling so budget
                    // cutoffs never depend on allocation order across partitions.
                    let matched_spelling = self.format_concept(fragment.matched(), false);
                    let binding_key = name_bindings
                        .iter()
                        .map(|(name_id, bound)| (*name_id, self.format_concept(bound, false)))
                        .chain(output_bindings.iter().map(|(output_id, bound)| (distinct_names.len() + *output_id, self.format_concept(bound, false))))
                        .collect::<Vec<_>>();
                    candidates.push((
                        (differing, !agreeing, matched_spelling, binding_key),
                        ClauseCandidate { evidence: fragment, part_id, differing, any_differed, agreeing, name_bindings, output_bindings, routes },
                    ));
                }

                if candidates.is_empty() {
                    any_empty = true;
                    break;
                }
                candidates.sort_by(|left, right| left.0.cmp(&right.0));
                candidates_by_clause.push(candidates.into_iter().map(|(_, candidate)| candidate).collect::<Vec<_>>());
            }

            if any_empty || !any_can_agree || part_ids.len() < clauses.len() {
                continue;
            }

            let order = clause_search_order(&candidates_by_clause, &clause_name_sets, &clause_output_sets, &clause_degrees, &clause_spellings);
            let mut suffix_min_differing = vec![0; order.len() + 1];
            let mut suffix_can_agree = vec![false; order.len() + 1];
            for depth in (0..order.len()).rev() {
                let clause_candidates = &candidates_by_clause[order[depth]];
                let min_diff = clause_candidates.iter().map(|candidate| candidate.differing).min().unwrap_or(0);
                let can_agree = clause_candidates.iter().any(|candidate| candidate.agreeing);
                suffix_min_differing[depth] = suffix_min_differing[depth + 1] + min_diff;
                suffix_can_agree[depth] = suffix_can_agree[depth + 1] || can_agree;
            }

            let plan = AlignmentPlan {
                candidates: &candidates_by_clause,
                order: &order,
                suffix_min_differing: &suffix_min_differing,
                suffix_can_agree: &suffix_can_agree,
                is_entity: &is_entity,
                budget,
            };
            let mut search = AlignmentSearch::new(&plan, part_ids.len(), distinct_names.len(), output_list.len());
            search.run();

            if search.budget_exceeded {
                skipped_sources.insert(source.concept);
                continue;
            }
            let Some(distance) = search.best_distance.filter(|_| !search.best_rows.is_empty()) else {
                continue;
            };

            for matched_row in search.best_rows {
                let mut evidence = Vec::with_capacity(clauses.len());
                let mut values_by_name = vec![BTreeSet::<ConceptId>::new(); distinct_names.len()];
                let mut raw_outputs = vec![None; output_list.len()];
                for (clause_index, &candidate_index) in matched_row.candidates_by_clause.iter().enumerate() {
                    let candidate = &candidates_by_clause[clause_index][candidate_index];
                    evidence.push(candidate.evidence.with_source_route_products(matched_row.routes.clone()));
                    for (name_id, value) in &candidate.name_bindings {
                        values_by_name[*name_id].insert(value.clone());
                    }
                    for (output_id, value) in &candidate.output_bindings {
                        raw_outputs[*output_id] = Some(value.clone());
                    }
                }
                let reverse_map = build_reverse_name_map(&distinct_names, &values_by_name);
                let alignments = collect_alignments(&distinct_names, &values_by_name);
                let mut assignment = ProjectionAssignment::new();
                for (output_id, output_percept) in output_list.iter().enumerate() {
                    if let Some(value) = &raw_outputs[output_id] {
                        let mapped = self.respecialize_concept(value, &reverse_map);
                        assignment.insert(output_percept.clone(), mapped);
                    }
                }
                completions.push(Completion::from_parts(assignment, evidence, Vec::new(), CompletionGrade::Generalized { distance }, alignments));
            }
        }

        Some(GeneralizedCompletions { completions, skipped_sources })
    }

    // Names that fill ordered positions become hidden blanks. Members of an
    // unordered group keep matching by identity, so their remainders behave
    // as they do under `@`.
    fn open_ordered_names(
        &mut self,
        concept: &ConceptId,
        ordered_position: bool,
        reserved: &BTreeSet<ConceptId>,
        occurrences: &mut Vec<NameOccurrence>,
        next_blank: &mut usize,
    ) -> Option<ConceptId> {
        match &concept.0.kind {
            ConceptKind::Named(_) | ConceptKind::Entity(_) if ordered_position => {
                let blank = self.hidden_blank(reserved, next_blank);
                occurrences.push(NameOccurrence { blank: blank.clone(), name: concept.clone() });
                Some(blank)
            }
            ConceptKind::Ordered { components } => {
                let components = components.clone();
                let opened = components
                    .iter()
                    .map(|component| self.open_ordered_names(component, true, reserved, occurrences, next_blank))
                    .collect::<Option<Vec<_>>>()?;
                Some(self.reference_ordered(opened))
            }
            ConceptKind::Unordered => {
                let members = concept.0.subconcepts.clone();
                let mut opened = ConceptMap::new();
                for (member, relevance) in members {
                    opened.insert(self.open_ordered_names(&member, false, reserved, occurrences, next_blank)?, relevance);
                }
                self.reference_map(&opened)
            }
            ConceptKind::Named(_) | ConceptKind::Entity(_) | ConceptKind::EntityVar(_) | ConceptKind::VocabVar(_) | ConceptKind::Percept { .. } => {
                Some(concept.clone())
            }
        }
    }

    fn hidden_blank(&mut self, reserved: &BTreeSet<ConceptId>, next_blank: &mut usize) -> ConceptId {
        loop {
            let blank = self.reference_percept(&format!("generalized-{next_blank}"));
            *next_blank += 1;
            if !reserved.contains(&blank) {
                return blank;
            }
        }
    }

    /// Maps unambiguously aligned case values back into the question's terms,
    /// recursively inside structured Concepts.
    pub(super) fn respecialize_concept(&mut self, value: &ConceptId, reverse_map: &BTreeMap<ConceptId, ConceptId>) -> ConceptId {
        if reverse_map.is_empty() {
            return value.clone();
        }
        if let Some(mapped) = reverse_map.get(value) {
            return mapped.clone();
        }
        match &value.0.kind {
            ConceptKind::Ordered { components } => {
                let components = components.clone();
                let mut changed = false;
                let mut mapped = Vec::with_capacity(components.len());
                for component in &components {
                    let next = self.respecialize_concept(component, reverse_map);
                    changed |= &next != component;
                    mapped.push(next);
                }
                if changed {
                    self.reference_ordered(mapped)
                } else {
                    value.clone()
                }
            }
            ConceptKind::Unordered => {
                let entries = value.0.subconcepts.clone();
                let mut changed = false;
                let mut mapped_entries = Vec::with_capacity(entries.len());
                for (member, relevance) in &entries {
                    let next = self.respecialize_concept(member, reverse_map);
                    changed |= &next != member;
                    mapped_entries.push((next, *relevance));
                }
                if !changed {
                    return value.clone();
                }
                let mut map = ConceptMap::new();
                for (member, relevance) in mapped_entries {
                    if self.add_union_concept(&mut map, member, false, relevance).is_none() {
                        return value.clone();
                    }
                }
                self.reference_map(&map).unwrap_or_else(|| value.clone())
            }
            ConceptKind::Named(_) | ConceptKind::Entity(_) | ConceptKind::EntityVar(_) | ConceptKind::VocabVar(_) | ConceptKind::Percept { .. } => {
                value.clone()
            }
        }
    }
}

/// Orders clauses for backtracking: start with the most constrained clause,
/// then prefer clauses connected to already-bound question names or outputs.
fn clause_search_order(
    candidates: &[Vec<ClauseCandidate>],
    clause_names: &[BTreeSet<usize>],
    clause_outputs: &[BTreeSet<usize>],
    clause_degrees: &[usize],
    clause_spellings: &[String],
) -> Vec<usize> {
    let count = candidates.len();
    let mut remaining = (0..count).collect::<Vec<_>>();
    let mut order = Vec::with_capacity(count);
    let mut bound_names = BTreeSet::new();
    let mut bound_outputs = BTreeSet::new();

    for step in 0..count {
        let best_pos = remaining
            .iter()
            .enumerate()
            .min_by_key(|(_, &clause_index)| {
                let clause_candidates = &candidates[clause_index];
                let min_diff = clause_candidates.iter().map(|candidate| candidate.differing).min().unwrap_or(0);
                // Count how many candidates achieve `min_diff` so unique or
                // rare anchors (like a single `[role]` clause) branch first
                // even when every same-width clause has the same total count.
                let min_diff_count = clause_candidates.iter().filter(|candidate| candidate.differing == min_diff).count();
                let (disconnected, shared) = if step == 0 {
                    (0_usize, 0_usize)
                } else {
                    let shared =
                        clause_names[clause_index].intersection(&bound_names).count() + clause_outputs[clause_index].intersection(&bound_outputs).count();
                    (usize::from(shared == 0), shared)
                };
                (
                    disconnected,
                    Reverse(shared),
                    min_diff_count,
                    clause_candidates.len(),
                    min_diff,
                    Reverse(clause_degrees[clause_index]),
                    &clause_spellings[clause_index],
                )
            })
            .map(|(pos, _)| pos)
            .unwrap();
        let chosen = remaining.remove(best_pos);
        bound_names.extend(clause_names[chosen].iter().copied());
        bound_outputs.extend(clause_outputs[chosen].iter().copied());
        order.push(chosen);
    }
    order
}

/// Builds a reverse map from case value to question name for every case value
/// that is the sole alignment of exactly one renamed question name.
fn build_reverse_name_map(distinct_names: &[ConceptId], values_by_name: &[BTreeSet<ConceptId>]) -> BTreeMap<ConceptId, ConceptId> {
    let mut reverse = BTreeMap::<ConceptId, Option<ConceptId>>::new();
    for (name_id, values) in values_by_name.iter().enumerate() {
        if values.len() != 1 {
            continue;
        }
        let case_value = values.iter().next().unwrap();
        let question_name = &distinct_names[name_id];
        if case_value == question_name {
            continue;
        }
        reverse.entry(case_value.clone()).and_modify(|slot| *slot = None).or_insert_with(|| Some(question_name.clone()));
    }
    reverse.into_iter().filter_map(|(case_value, question_name)| Some((case_value, question_name?))).collect()
}

/// Collects every differing `(question_name, case_value)` correspondence
/// observed in a generalized alignment.
fn collect_alignments(distinct_names: &[ConceptId], values_by_name: &[BTreeSet<ConceptId>]) -> Vec<CompletionAlignment> {
    let mut alignments = Vec::new();
    for (name_id, values) in values_by_name.iter().enumerate() {
        let question_name = &distinct_names[name_id];
        for case_value in values {
            if case_value != question_name {
                alignments.push(CompletionAlignment::new(question_name.clone(), case_value.clone()));
            }
        }
    }
    alignments
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::test_rng::Rng;

    // Reference brute-force matcher using the original eager Cartesian join so
    // the branch-and-bound solver can be checked for exact parity.
    fn brute_force_generalized(pangine: &mut Pangine, memory: &ConceptId, question: &ConceptId) -> Vec<Completion> {
        let mut outputs = BTreeSet::new();
        pangine.collect_output_percepts(question, &mut outputs);
        let mut occurrences = Vec::new();
        let opened = pangine.open_ordered_names(question, false, &outputs, &mut occurrences, &mut 0).unwrap();
        if occurrences.is_empty() {
            return Vec::new();
        }
        let mut experiences = BTreeMap::<QuestionSource, QuestionSnapshot>::new();
        for (key, routes) in pangine.question_snapshot(std::slice::from_ref(memory), &opened) {
            experiences.entry(key.0.clone()).or_default().insert(key, routes);
        }
        let mut completions = Vec::new();
        for experience in experiences.into_values() {
            let mut closest: Option<(usize, Vec<Completion>)> = None;
            let mut found_exact = false;
            for row in pangine.complete_question_snapshot(&opened, &experience, false).completions {
                let mut parts = BTreeSet::new();
                if !row.evidence().iter().all(|fragment| parts.insert(fragment.matched())) {
                    continue;
                }
                let mut differing = 0;
                let mut any_differed = false;
                let mut agreeing = false;
                let mut values = BTreeMap::<ConceptId, BTreeSet<ConceptId>>::new();
                let mut entity_forward = BTreeMap::<ConceptId, ConceptId>::new();
                let mut entity_reverse = BTreeMap::<ConceptId, ConceptId>::new();
                let mut ok = true;
                for occurrence in &occurrences {
                    let Some(bound) = row.binding(&occurrence.blank) else {
                        ok = false;
                        break;
                    };
                    let occ_is_entity = matches!(occurrence.name.0.kind, ConceptKind::Entity(_));
                    let bound_is_entity = matches!(bound.0.kind, ConceptKind::Entity(_));
                    if occ_is_entity != bound_is_entity {
                        ok = false;
                        break;
                    }
                    if occ_is_entity {
                        if entity_forward.get(&occurrence.name).is_some_and(|existing| existing != bound)
                            || entity_reverse.get(bound).is_some_and(|existing| existing != &occurrence.name)
                        {
                            ok = false;
                            break;
                        }
                        entity_forward.insert(occurrence.name.clone(), bound.clone());
                        entity_reverse.insert(bound.clone(), occurrence.name.clone());
                    }
                    if bound == &occurrence.name {
                        agreeing = true;
                    } else {
                        any_differed = true;
                        if !occ_is_entity {
                            differing += 1;
                        }
                    }
                    values.entry(occurrence.name.clone()).or_default().insert(bound.clone());
                }
                if !ok || !agreeing {
                    continue;
                }
                let split_values =
                    values.iter().filter(|(name, _)| !matches!(name.0.kind, ConceptKind::Entity(_))).map(|(_, set)| set.len() - 1).sum::<usize>();
                let distance = differing + split_values;
                if distance == 0 && !any_differed {
                    found_exact = true;
                    closest = None;
                    break;
                }
                match &mut closest {
                    Some((best, rows)) if distance == *best => rows.push(row),
                    Some((best, _)) if distance > *best => {}
                    _ => closest = Some((distance, vec![row])),
                }
            }
            if found_exact {
                continue;
            }
            if let Some((distance, rows)) = closest {
                for row in rows {
                    let mut values_by_name = BTreeMap::<ConceptId, BTreeSet<ConceptId>>::new();
                    for occurrence in &occurrences {
                        if let Some(bound) = row.binding(&occurrence.blank) {
                            values_by_name.entry(occurrence.name.clone()).or_default().insert(bound.clone());
                        }
                    }
                    let distinct_names = values_by_name.keys().cloned().collect::<Vec<_>>();
                    let values_vec = values_by_name.into_values().collect::<Vec<_>>();
                    let reverse_map = build_reverse_name_map(&distinct_names, &values_vec);
                    let alignments = collect_alignments(&distinct_names, &values_vec);
                    let assignment =
                        outputs.iter().filter_map(|output| Some((output.clone(), pangine.respecialize_concept(row.binding(output)?, &reverse_map)))).collect();
                    completions.push(Completion::from_parts(
                        assignment,
                        row.evidence().to_vec(),
                        Vec::new(),
                        CompletionGrade::Generalized { distance },
                        alignments,
                    ));
                }
            }
        }
        completions.sort();
        completions.dedup();
        completions
    }

    #[test]
    fn branch_and_bound_matches_brute_force_on_generated_multi_clause_cases() {
        const ENTITIES: [&str; 6] = ["[a]", "[b]", "[c]", "[d]", "[e]", "[f]"];
        const RELATIONS: [&str; 3] = ["[r1]", "[r2]", "[r3]"];
        let mut total_rows = 0;

        for seed in 0..48 {
            let mut rng = Rng::new(seed + 0xB00D);
            let mut pangine = Pangine::new();
            for _ in 0..6 {
                let clause_count = 2 + rng.below(3);
                let clauses = (0..clause_count)
                    .map(|_| {
                        let left = ENTITIES[rng.below(ENTITIES.len())];
                        let rel = RELATIONS[rng.below(RELATIONS.len())];
                        let right = ENTITIES[rng.below(ENTITIES.len())];
                        format!("({left}->{rel}->{right})")
                    })
                    .collect::<String>();
                pangine.reference_concept(&format!("{{memory}} ~= {clauses}")).unwrap();
            }

            let memory = pangine.reference_percept("memory");
            for _ in 0..4 {
                let clause_count = 2 + rng.below(2);
                let clauses = (0..clause_count)
                    .map(|index| {
                        let left = ENTITIES[rng.below(ENTITIES.len())];
                        let rel = RELATIONS[rng.below(RELATIONS.len())];
                        if index == clause_count - 1 {
                            format!("({left}->{rel}->{{out}})")
                        } else {
                            let right = ENTITIES[rng.below(ENTITIES.len())];
                            format!("({left}->{rel}->{right})")
                        }
                    })
                    .collect::<String>();
                let question = pangine.reference_concept(&clauses).unwrap().unwrap();
                let mut fast =
                    pangine.generalized_completions(&question, |engine, opened| engine.question_snapshot(std::slice::from_ref(&memory), opened)).unwrap();
                assert!(fast.skipped_sources.is_empty(), "seed {seed}: {clauses}");
                fast.completions.sort();
                fast.completions.dedup();
                let expected = brute_force_generalized(&mut pangine, &memory, &question);
                assert!(fast.completions == expected, "seed {seed}: {clauses}");
                total_rows += expected.len();
            }
        }
        assert!(total_rows > 100, "generated cases should exercise many generalized rows: {total_rows}");
    }

    #[test]
    fn branch_and_bound_matches_brute_force_on_mixed_entity_and_vocab_cases() {
        const ENTITIES: [&str; 6] = ["<e0>", "<e1>", "<e2>", "<e3>", "<e4>", "<e5>"];
        const MIXED_TERMS: [&str; 8] = ["<e0>", "<e1>", "<e2>", "<e3>", "<e4>", "<e5>", "[v0]", "[v1]"];
        const RELATIONS: [&str; 3] = ["[r1]", "[r2]", "[r3]"];
        let mut total_rows = 0;
        let mut zero_distance_rows = 0;

        for seed in 0..48 {
            let mut rng = Rng::new(seed + 0xE271);
            let mut pangine = Pangine::new();
            for _ in 0..6 {
                let clause_count = 2 + rng.below(3);
                let clauses = (0..clause_count)
                    .map(|_| {
                        let left = MIXED_TERMS[rng.below(MIXED_TERMS.len())];
                        let rel = RELATIONS[rng.below(RELATIONS.len())];
                        let right = MIXED_TERMS[rng.below(MIXED_TERMS.len())];
                        format!("({left}->{rel}->{right})")
                    })
                    .collect::<String>();
                pangine.reference_concept(&format!("{{memory}} ~= {clauses}")).unwrap();
            }

            let memory = pangine.reference_percept("memory");
            for _ in 0..4 {
                let clause_count = 2 + rng.below(2);
                let clauses = (0..clause_count)
                    .map(|index| {
                        let left = if index == 0 { ENTITIES[rng.below(ENTITIES.len())] } else { MIXED_TERMS[rng.below(MIXED_TERMS.len())] };
                        let rel = RELATIONS[rng.below(RELATIONS.len())];
                        if index == clause_count - 1 {
                            format!("({left}->{rel}->{{out}})")
                        } else {
                            let right = MIXED_TERMS[rng.below(MIXED_TERMS.len())];
                            format!("({left}->{rel}->{right})")
                        }
                    })
                    .collect::<String>();
                let question = pangine.reference_concept(&clauses).unwrap().unwrap();
                let mut fast =
                    pangine.generalized_completions(&question, |engine, opened| engine.question_snapshot(std::slice::from_ref(&memory), opened)).unwrap();
                assert!(fast.skipped_sources.is_empty(), "seed {seed}: {clauses}");
                fast.completions.sort();
                fast.completions.dedup();
                let expected = brute_force_generalized(&mut pangine, &memory, &question);
                assert!(fast.completions == expected, "seed {seed}: {clauses}");
                total_rows += expected.len();
                zero_distance_rows += expected.iter().filter(|row| row.grade() == CompletionGrade::Generalized { distance: 0 }).count();
            }
        }
        assert!(total_rows > 100, "mixed entity cases should exercise many generalized rows: {total_rows}");
        assert!(zero_distance_rows > 20, "mixed entity cases should exercise distance-0 entity isomorphisms: {zero_distance_rows}");
    }
}

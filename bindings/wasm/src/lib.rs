#![forbid(unsafe_code)]

use pangine::{AnswerPossibility, BipolarPossibility, CompletionGrade, ConceptId, ConceptKind, Pangine, Relevance, SchemaTier};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use wasm_bindgen::prelude::*;

const WILSON_Z_95: f64 = 1.96;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExecutionView {
    command: String,
    canonical: String,
    console_lines: Vec<String>,
    current_concept: Option<usize>,
    concept_count: usize,
    nodes: Vec<ConceptNode>,
    edges: Vec<ConceptEdge>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConceptNode {
    id: usize,
    kind: &'static str,
    label: String,
    canonical: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConceptEdge {
    id: String,
    source: usize,
    target: usize,
    role: &'static str,
    owner: Option<usize>,
    x_coefficient: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InspectionView {
    projection: String,
    is_bipolar: bool,
    possibilities: Vec<PossibilityView>,
    novelty_probability: f64,
    novelty_probability_text: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PossibilityView {
    value: String,
    count: String,
    pos: String,
    neg: String,
    status: &'static str,
    beta_mean: f64,
    beta_variance: f64,
    wilson_lcb: f64,
    probability: f64,
    probability_text: String,
    complete_rows: usize,
    top_tie: bool,
    support: Vec<SupportView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AlignmentView {
    question: String,
    case_value: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SupportView {
    grade: &'static str,
    distance: Option<usize>,
    weight: String,
    sources: Vec<SourceView>,
    alignments: Vec<AlignmentView>,
    #[serde(skip_serializing_if = "Option::is_none")]
    schema: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SourceView {
    subject: String,
    concept: String,
    count: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pos: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    neg: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MotifSummaryView {
    label: String,
    concept: String,
    target_relation: String,
    bic_score: f64,
    graph_support: String,
    total_occurrences: String,
    outcomes: Vec<SchemaOutcomeView>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SchemaOutcomeView {
    value: String,
    count: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SchemaView {
    tier: &'static str,
    concept: String,
    total_support: String,
    outcomes: Vec<SchemaOutcomeView>,
}

struct SessionCore {
    engine: Pangine,
    current: Option<ConceptId>,
    // The statement that produced `current`. Console commands leave both alone.
    command: String,
}

struct GraphBuilder<'a> {
    engine: &'a Pangine,
    visited: BTreeSet<usize>,
    nodes: Vec<ConceptNode>,
    edges: Vec<ConceptEdge>,
}

impl Default for SessionCore {
    fn default() -> Self {
        Self { engine: Pangine::new(), current: None, command: String::new() }
    }
}

impl SessionCore {
    fn execute(&mut self, command: &str) -> Result<String, String> {
        if let Some(output) = self.engine.debug_console_command(command) {
            return self.serialize(output?);
        }
        self.current = self.engine.reference_concept(command).map_err(|error| error.to_string())?;
        self.command = command.to_owned();
        self.serialize(self.engine.debug_console_lines(self.current.as_ref()))
    }

    fn run(&mut self, command: &str) -> Result<String, String> {
        let concept = self.engine.reference_concept(command).map_err(|error| error.to_string())?;
        Ok(concept.map_or_else(|| "[]".to_owned(), |concept| self.engine.format_concept(&concept, false)))
    }

    fn perform(&mut self, command: &str) -> Result<bool, String> {
        Ok(self.engine.reference_concept(command).map_err(|error| error.to_string())?.is_some())
    }

    fn partition_of(&mut self, experience: &str) -> Result<Option<usize>, String> {
        let concept = self.engine.reference_concept(experience).map_err(|error| error.to_string())?;
        Ok(concept.and_then(|concept| self.engine.partition_of(&concept)))
    }

    fn schemas(&mut self, memory: &str) -> Result<String, String> {
        let percept =
            self.engine.reference_concept(memory).map_err(|error| error.to_string())?.ok_or_else(|| "schemas expects one mutable Percept memory".to_owned())?;
        let views = self
            .engine
            .schemas(&percept)
            .into_iter()
            .map(|schema| {
                let tier = match schema.tier() {
                    SchemaTier::Level1 => "L1",
                    SchemaTier::Level2 => "L2",
                };
                let mut outcomes = schema.outcome_support().iter().map(|(value, count)| (self.engine.format_concept(value, false), *count)).collect::<Vec<_>>();
                outcomes.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
                SchemaView {
                    tier,
                    concept: self.engine.format_concept(schema.concept(), false),
                    total_support: schema.total_support().to_string(),
                    outcomes: outcomes.into_iter().map(|(value, count)| SchemaOutcomeView { value, count: count.to_string() }).collect(),
                }
            })
            .collect::<Vec<_>>();
        serde_json::to_string(&views).map_err(|error| error.to_string())
    }

    fn motifs(&mut self, memory: &str) -> Result<String, String> {
        let percept =
            self.engine.reference_concept(memory).map_err(|error| error.to_string())?.ok_or_else(|| "motifs expects one mutable Percept memory".to_owned())?;
        let views = self
            .engine
            .motifs(&percept)
            .into_iter()
            .map(|motif| {
                let mut outcomes = motif.outcome_support().iter().map(|(value, count)| (self.engine.format_concept(value, false), *count)).collect::<Vec<_>>();
                outcomes.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
                MotifSummaryView {
                    label: self.engine.format_concept(motif.label(), false),
                    concept: self.engine.format_concept(motif.concept(), false),
                    target_relation: motif.target_relation().to_owned(),
                    bic_score: motif.bic_score(),
                    graph_support: motif.graph_support().to_string(),
                    total_occurrences: motif.total_occurrences().to_string(),
                    outcomes: outcomes.into_iter().map(|(value, count)| SchemaOutcomeView { value, count: count.to_string() }).collect(),
                }
            })
            .collect::<Vec<_>>();
        serde_json::to_string(&views).map_err(|error| error.to_string())
    }

    fn choose_conservative(&mut self, operand: &str, z: f64) -> Result<String, String> {
        let projection = self
            .engine
            .reference_concept(operand)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "choose_conservative expects one linked Answer operand".to_owned())?;
        let answer = self.engine.answer_view(&projection).ok_or_else(|| "operand is not part of one linked Answer".to_owned())?;
        let selected = answer.choose_conservative(&mut self.engine, z);
        Ok(selected.map_or_else(|| "[]".to_owned(), |choice| self.engine.format_concept(choice.selected(), false)))
    }

    fn inspect(&mut self, operand: &str) -> Result<String, String> {
        let projection =
            self.engine.reference_concept(operand).map_err(|error| error.to_string())?.ok_or_else(|| "inspect expects one linked Answer operand".to_owned())?;
        let answer = self.engine.answer_view(&projection).ok_or_else(|| "operand is not part of one linked Answer".to_owned())?;
        let is_bipolar = answer.is_bipolar();
        let possibilities = answer.possibilities(&mut self.engine).ok_or_else(|| "linked Answer could not be inspected".to_owned())?;
        let bipolar_map: BTreeMap<String, BipolarPossibility> = answer
            .bipolar_possibilities(&mut self.engine)
            .ok_or_else(|| "linked Answer could not be inspected".to_owned())?
            .into_iter()
            .map(|bp| (self.engine.format_concept(bp.value(), false), bp))
            .collect();
        let novelty = answer.novelty_probability(&mut self.engine).ok_or_else(|| "linked Answer could not be inspected".to_owned())?;
        let view = InspectionView {
            projection: self.engine.format_concept(&projection, false),
            is_bipolar,
            possibilities: possibilities
                .iter()
                .map(|possibility| {
                    let key = self.engine.format_concept(possibility.value(), false);
                    self.possibility_view(possibility, bipolar_map.get(&key), is_bipolar)
                })
                .collect(),
            novelty_probability: novelty.as_f64(),
            novelty_probability_text: novelty.to_string(),
        };
        serde_json::to_string(&view).map_err(|error| error.to_string())
    }

    fn possibility_view(&self, possibility: &AnswerPossibility, bipolar: Option<&BipolarPossibility>, is_bipolar: bool) -> PossibilityView {
        let support = possibility
            .support()
            .iter()
            .map(|support| {
                let (grade, distance) = match support.grade() {
                    CompletionGrade::Exact => ("exact", None),
                    CompletionGrade::Composed => ("composed", None),
                    CompletionGrade::SchemaL1 { unmatched_clauses, .. } => ("schema_l1", Some(unmatched_clauses)),
                    CompletionGrade::Generalized { distance } => ("generalized", Some(distance)),
                    CompletionGrade::ConcretePartial { unmatched_clauses, .. } => ("concrete_partial", Some(unmatched_clauses)),
                    CompletionGrade::SchemaL2 { unmatched_clauses, .. } => ("schema_l2", Some(unmatched_clauses)),
                    CompletionGrade::GlobalBackoff => ("global_backoff", None),
                };
                let sources = support
                    .sources()
                    .iter()
                    .map(|source| {
                        let ev = source.evidence();
                        SourceView {
                            subject: self.engine.format_concept(source.subject(), false),
                            concept: self.engine.format_concept(source.concept(), false),
                            count: source.relevance().count().to_string(),
                            pos: is_bipolar.then(|| ev.pos().to_string()),
                            neg: is_bipolar.then(|| ev.neg().to_string()),
                        }
                    })
                    .collect();
                let mut alignments = support
                    .alignments()
                    .iter()
                    .map(|alignment| AlignmentView {
                        question: self.engine.format_concept(alignment.question(), false),
                        case_value: self.engine.format_concept(alignment.case_value(), false),
                    })
                    .collect::<Vec<_>>();
                alignments.sort_by(|left, right| left.question.cmp(&right.question).then_with(|| left.case_value.cmp(&right.case_value)));
                let schema = support.schema().map(|schema| self.engine.format_concept(schema, false));
                SupportView { grade, distance, weight: support.weight().count().to_string(), sources, alignments, schema }
            })
            .collect();
        let evidence = bipolar.map_or_else(|| possibility.evidence(), BipolarPossibility::evidence);
        PossibilityView {
            value: self.engine.format_concept(possibility.value(), false),
            count: possibility.strength().count().to_string(),
            pos: evidence.pos().to_string(),
            neg: evidence.neg().to_string(),
            status: bipolar.map_or_else(|| evidence.status().as_str(), |bp| bp.status().as_str()),
            beta_mean: bipolar.map_or_else(|| evidence.beta_mean(1.0, 1.0), BipolarPossibility::beta_mean),
            beta_variance: bipolar.map_or_else(|| evidence.beta_variance(1.0, 1.0), BipolarPossibility::beta_variance),
            wilson_lcb: bipolar.map_or_else(|| evidence.wilson_lcb(WILSON_Z_95), |bp| bp.wilson_lcb(WILSON_Z_95)),
            probability: possibility.probability().as_f64(),
            probability_text: possibility.probability().to_string(),
            complete_rows: possibility.complete_rows(),
            top_tie: possibility.is_top_tie(),
            support,
        }
    }

    fn snapshot(&self) -> Result<String, String> {
        self.serialize(self.engine.debug_console_lines(self.current.as_ref()))
    }

    fn serialize(&self, console_lines: Vec<String>) -> Result<String, String> {
        let current = self.current.as_ref();
        let mut graph = GraphBuilder::new(&self.engine);
        if let Some(concept) = current {
            graph.visit(concept);
        }
        let (nodes, edges) = graph.finish();

        let view = ExecutionView {
            command: self.command.clone(),
            canonical: current.map_or_else(|| "[]".to_owned(), |concept| self.engine.format_concept(concept, false)),
            console_lines,
            current_concept: current.map(ConceptId::index),
            concept_count: self.engine.concept_count(),
            nodes,
            edges,
        };

        serde_json::to_string(&view).map_err(|error| error.to_string())
    }
}

impl<'a> GraphBuilder<'a> {
    fn new(engine: &'a Pangine) -> Self {
        Self { engine, visited: BTreeSet::new(), nodes: Vec::new(), edges: Vec::new() }
    }

    fn finish(self) -> (Vec<ConceptNode>, Vec<ConceptEdge>) {
        (self.nodes, self.edges)
    }

    fn visit(&mut self, concept: &ConceptId) {
        if !self.visited.insert(concept.index()) {
            return;
        }

        let Some(kind) = self.engine.concept_kind(concept).cloned() else {
            return;
        };
        let (kind_name, label) = match &kind {
            ConceptKind::Named(name) => ("named", name.clone()),
            ConceptKind::Entity(name) => ("entity", name.clone()),
            ConceptKind::EntityVar(name) => ("entityVar", name.clone()),
            ConceptKind::VocabVar(name) => ("vocabVar", name.clone()),
            ConceptKind::Percept { name } => ("percept", name.clone()),
            ConceptKind::Unordered => ("unordered", "unordered composition".to_owned()),
            ConceptKind::Ordered { .. } => ("ordered", "ordered composition".to_owned()),
        };

        self.nodes.push(ConceptNode { id: concept.index(), kind: kind_name, label, canonical: self.engine.format_concept(concept, false) });

        match kind {
            ConceptKind::Named(_) | ConceptKind::Entity(_) | ConceptKind::EntityVar(_) | ConceptKind::VocabVar(_) => {}
            ConceptKind::Percept { .. } => {
                for (index, (relevance, child)) in self.engine.get_relevance_map(concept).into_iter().enumerate() {
                    self.add_edge(concept, &child, "member", Some(concept.index()), index, relevance);
                }
            }
            ConceptKind::Unordered => {
                for (index, (relevance, child)) in self.engine.get_relevance_map(concept).into_iter().enumerate() {
                    self.add_edge(concept, &child, "member", Some(concept.index()), index, relevance);
                }
            }
            ConceptKind::Ordered { components } => {
                for (index, component) in components.iter().enumerate() {
                    self.add_edge(concept, component, "component", Some(concept.index()), index, Relevance::DEFAULT);
                }

                for (index, adjacent) in components.windows(2).enumerate() {
                    self.add_edge(&adjacent[0], &adjacent[1], "sequence", Some(concept.index()), index, Relevance::DEFAULT);
                }
            }
        }
    }

    fn add_edge(&mut self, source: &ConceptId, target: &ConceptId, role: &'static str, owner: Option<usize>, ordinal: usize, relevance: Relevance) {
        self.visit(source);
        self.visit(target);
        self.edges.push(ConceptEdge {
            id: format!("{}-{role}-{ordinal}-{}", owner.unwrap_or(source.index()), target.index()),
            source: source.index(),
            target: target.index(),
            role,
            owner,
            x_coefficient: relevance.count().to_string(),
        });
    }
}

/// A browser-local Pangine engine and disposable visualization view.
#[wasm_bindgen]
pub struct PangineSession {
    core: SessionCore,
}

#[wasm_bindgen]
impl PangineSession {
    /// Creates an empty browser-local Pangine session.
    #[wasm_bindgen(constructor)]
    pub fn new() -> Self {
        Self { core: SessionCore::default() }
    }

    /// Executes Pangine syntax, or a console command such as `help`,
    /// `inspect operand`, `seed n`, or `partitions n`, and returns its console
    /// output and graph view as JSON. A console command keeps the current
    /// result and replaces only the console output.
    pub fn execute(&mut self, command: &str) -> Result<String, JsValue> {
        self.core.execute(command).map_err(|error| JsValue::from_str(&error))
    }

    /// Runs Pangine syntax and returns the result's canonical spelling,
    /// without building the graph view or console output.
    pub fn run(&mut self, command: &str) -> Result<String, JsValue> {
        self.core.run(command).map_err(|error| JsValue::from_str(&error))
    }

    /// Runs Pangine syntax without formatting its result and returns whether
    /// it produced a Concept. Use it when only that matters: `~=` returns the
    /// whole memory, and a question that finds nothing returns `[]`.
    pub fn perform(&mut self, command: &str) -> Result<bool, JsValue> {
        self.core.perform(command).map_err(|error| JsValue::from_str(&error))
    }

    /// Inspects one linked answer and returns its possibilities as JSON, most
    /// probable first. Each has its value, evidence count, probability as a
    /// number and as text, complete rows, and whether it is a top tie, with
    /// the support behind its count: each support's grade, distance, weight,
    /// and sources. Counts are strings, so 64-bit values survive JavaScript.
    pub fn inspect(&mut self, operand: &str) -> Result<String, JsValue> {
        self.core.inspect(operand).map_err(|error| JsValue::from_str(&error))
    }

    /// Returns the current disposable graph view as JSON.
    pub fn snapshot(&self) -> Result<String, JsValue> {
        self.core.snapshot().map_err(|error| JsValue::from_str(&error))
    }

    /// Replaces the browser-local engine with a new empty session.
    pub fn reset(&mut self) -> Result<String, JsValue> {
        self.core = SessionCore::default();
        self.snapshot()
    }

    /// Seeds the generator that `^~` draws from. JavaScript passes the seed as
    /// a BigInt. A new or reset session starts from seed 0.
    pub fn set_sample_seed(&mut self, seed: u64) {
        self.core.engine.set_sample_seed(seed);
    }

    /// Divides the session's remembered experience among `count` partition
    /// engines, which take turns in the browser. Answers do not change, and
    /// one partition brings everything back together. Returns false for zero.
    pub fn set_partitions(&mut self, count: usize) -> bool {
        self.core.engine.set_partitions(count)
    }

    /// Returns how many partitions hold the session's remembered experience.
    pub fn partition_count(&self) -> usize {
        self.core.engine.partition_count()
    }

    /// Loses one partition and the experience it holds. Returns false when
    /// there is no partition engine at `index`.
    pub fn drop_partition(&mut self, index: usize) -> bool {
        self.core.engine.drop_partition(index)
    }

    /// Returns the partition that a Concept, written in Pangine syntax, routes
    /// to as an experience, or undefined when the text is no Concept.
    pub fn partition_of(&mut self, experience: &str) -> Result<Option<usize>, JsValue> {
        self.core.partition_of(experience).map_err(|error| JsValue::from_str(&error))
    }

    /// Returns the currently consolidated schemas for one mutable memory
    /// Percept as JSON.
    pub fn schemas(&mut self, memory: &str) -> Result<String, JsValue> {
        self.core.schemas(memory).map_err(|error| JsValue::from_str(&error))
    }

    /// Returns the BIC-discovered hierarchical Pass-1 motifs for one mutable
    /// memory Percept as JSON (populated after running `chunk {memory} [rel]`).
    pub fn motifs(&mut self, memory: &str) -> Result<String, JsValue> {
        self.core.motifs(memory).map_err(|error| JsValue::from_str(&error))
    }

    /// Chooses the conservative Wilson lower-confidence-bound candidate for
    /// one linked Answer operand without collapsing the live answer, returning
    /// its canonical Concept spelling (or `[]` when empty).
    pub fn choose_conservative(&mut self, operand: &str, z: f64) -> Result<String, JsValue> {
        self.core.choose_conservative(operand, z).map_err(|error| JsValue::from_str(&error))
    }
}

impl Default for PangineSession {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executes_real_pangine_and_exposes_canonical_structure() {
        let mut session = SessionCore::default();
        session.execute("[cat]").unwrap();
        let json = session.execute("[cat]->[eats]->[food]").unwrap();
        let view: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(view["canonical"], "[cat]->[eats]->[food]");
        let ordered = view["nodes"].as_array().unwrap().iter().find(|node| node["kind"] == "ordered").unwrap();
        let ordered_id = ordered["id"].as_u64().unwrap();
        let edges = view["edges"].as_array().unwrap();
        assert_eq!(edges.iter().filter(|edge| edge["role"] == "component" && edge["owner"] == ordered_id).count(), 3);
        assert_eq!(edges.iter().filter(|edge| edge["role"] == "sequence" && edge["owner"] == ordered_id).count(), 2);
    }

    #[test]
    fn escaped_text_keeps_its_exact_label_and_canonical_spelling() {
        let mut session = SessionCore::default();
        let json = session.execute(r#"["C:\\Library\\Track 01.wav"]"#).unwrap();
        let view: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(view["canonical"], r#"["C:\\Library\\Track 01.wav"]"#);
        assert_eq!(view["nodes"][0]["kind"], "named");
        assert_eq!(view["nodes"][0]["label"], r"C:\Library\Track 01.wav");
    }

    #[test]
    fn unordered_compositions_expose_members_without_a_synthetic_union_node_contract() {
        let mut session = SessionCore::default();
        let json = session.execute("[cat][dog]").unwrap();
        let view: serde_json::Value = serde_json::from_str(&json).unwrap();

        let unordered = view["nodes"].as_array().unwrap().iter().find(|node| node["kind"] == "unordered").unwrap();
        let unordered_id = unordered["id"].as_u64().unwrap();
        let member_edges =
            view["edges"].as_array().unwrap().iter().filter(|edge| edge["role"] == "member" && edge["owner"] == unordered_id).collect::<Vec<_>>();
        assert_eq!(member_edges.len(), 2);
        for edge in member_edges {
            assert_eq!(edge["xCoefficient"], "1");
        }
    }

    #[test]
    fn full_width_coefficients_serialize_without_javascript_number_loss() {
        let mut session = SessionCore::default();
        let json = session.execute("x9223372036854775807[cat]").unwrap();
        let view: serde_json::Value = serde_json::from_str(&json).unwrap();

        let member = view["edges"].as_array().unwrap().iter().find(|edge| edge["role"] == "member").unwrap();
        assert_eq!(member["xCoefficient"], "9223372036854775807");
    }

    #[test]
    fn percept_state_uses_relevance_bearing_member_edges() {
        let mut session = SessionCore::default();
        session.execute("{memory} ~= [cat]").unwrap();
        session.execute("{memory} ~= [cat]").unwrap();
        let json = session.execute("{memory}").unwrap();
        let view: serde_json::Value = serde_json::from_str(&json).unwrap();

        let percept = view["nodes"].as_array().unwrap().iter().find(|node| node["kind"] == "percept").unwrap();
        let percept_id = percept["id"].as_u64().unwrap();
        let state_member = view["edges"].as_array().unwrap().iter().find(|edge| edge["role"] == "member" && edge["owner"] == percept_id).unwrap();
        assert_eq!(state_member["xCoefficient"], "2");
        assert!(!view["edges"].as_array().unwrap().iter().any(|edge| edge["role"] == "root"));
    }

    #[test]
    fn reset_returns_to_null() {
        let mut session = SessionCore::default();
        session.execute("{memory} = [cat]").unwrap();
        session = SessionCore::default();
        let json = session.snapshot().unwrap();
        let view: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(view["canonical"], "[]");
        assert_eq!(view["nodes"], serde_json::json!([]));
    }

    #[test]
    fn current_output_follows_the_global_live_concept_contract() {
        let mut session = SessionCore::default();
        session.execute("[cat]").unwrap();
        let json = session.execute("${*}").unwrap();
        let view: serde_json::Value = serde_json::from_str(&json).unwrap();

        assert_eq!(view["canonical"], "[cat]");
        assert_eq!(view["consoleLines"], serde_json::json!(["  [cat]"]));
    }

    #[test]
    fn shared_answers_can_be_revealed_and_extended_in_the_browser_runtime() {
        let mut session = SessionCore::default();
        session.execute("([cat]->[eats]->[fish])([dog]->[eats]->[bone]) @ {animal}->[eats]->{food}").unwrap();
        session.execute("([cat]->[lives-in]->[house])([dog]->[lives-in]->[yard]) @ {animal}->[lives-in]->{home}").unwrap();

        let linked: serde_json::Value = serde_json::from_str(&session.execute("&{animal}").unwrap()).unwrap();
        assert_eq!(linked["consoleLines"], serde_json::json!(["  {animal}->[eats]->{food}", "  {animal}->[lives-in]->{home}"]));

        let possibilities: serde_json::Value = serde_json::from_str(&session.execute("$(&{animal})").unwrap()).unwrap();
        assert_eq!(
            possibilities["consoleLines"],
            serde_json::json!(["  ([cat]->[eats]->[fish])([cat]->[lives-in]->[house])", "  ([dog]->[eats]->[bone])([dog]->[lives-in]->[yard])"])
        );
    }

    #[test]
    fn a_seeded_session_repeats_its_draws() {
        let draws = |seed: Option<u64>| {
            let mut session = PangineSession::new();
            if let Some(seed) = seed {
                session.set_sample_seed(seed);
            }
            session.core.execute("{choice} = x2[tea]x3[coffee]").unwrap();
            (0..24)
                .map(|_| {
                    let view: serde_json::Value = serde_json::from_str(&session.core.execute("^~{choice}").unwrap()).unwrap();
                    view["canonical"].as_str().unwrap().to_owned()
                })
                .collect::<Vec<_>>()
        };

        assert_eq!(draws(None), draws(Some(0)), "a new session starts from seed 0");
        assert_eq!(draws(Some(7)), draws(Some(7)));
        assert_ne!(draws(Some(7)), draws(None));
    }

    #[test]
    fn console_commands_run_in_the_workbench_without_replacing_the_result() {
        let mut session = SessionCore::default();
        for statement in ["{world} ~= [morning]->[birds]", "{world} ~= [morning]->[birds]", "{world} ~= [morning]->[traffic]", "{world} @ [morning]->{answer}"]
        {
            session.execute(statement).unwrap();
        }

        let inspected: serde_json::Value = serde_json::from_str(&session.execute("inspect {answer}").unwrap()).unwrap();
        assert_eq!(
            inspected["consoleLines"],
            serde_json::json!([
                "  * +2, p=2/3, 1 row: [birds]",
                "      +2 from {world}: [morning]->[birds]",
                "    +1, p=1/3, 1 row: [traffic]",
                "      +1 from {world}: [morning]->[traffic]"
            ])
        );
        assert_eq!(inspected["command"], "{world} @ [morning]->{answer}");
        assert_eq!(inspected["canonical"], "([morning]->[birds])([morning]->[traffic])");

        let seeded: serde_json::Value = serde_json::from_str(&session.execute("seed 3").unwrap()).unwrap();
        assert_eq!(seeded["consoleLines"], serde_json::json!([]));
        let help: serde_json::Value = serde_json::from_str(&session.execute("help").unwrap()).unwrap();
        assert_eq!(help["consoleLines"][0], "Commands:");
        assert_eq!(session.execute("inspect {missing}"), Err("operand is not part of one linked Answer".to_owned()));
    }

    #[test]
    fn inspect_reports_each_possibility_with_its_graded_support() {
        let mut session = SessionCore::default();
        for statement in [
            "{options} ~= [hall]->[north]->[left]",
            "{options} ~= [hall]->[north]->[right]",
            "{trips} ~= [lobby]->[north]->[left]",
            "{options} @ [hall]->[north]->{way}",
            "{trips} @~ [hall]->[north]->{trip-way}",
            "{way} @+= {trip-way}",
        ] {
            session.run(statement).unwrap();
        }

        let view: serde_json::Value = serde_json::from_str(&session.inspect("{way}").unwrap()).unwrap();
        assert_eq!(view["projection"], "{way}");
        let left = &view["possibilities"][0];
        assert_eq!(left["value"], "[left]");
        assert_eq!(left["count"], "2");
        assert_eq!(left["probabilityText"], "7/12");
        assert!((left["probability"].as_f64().unwrap() - 7.0 / 12.0).abs() < 1e-12);
        assert_eq!(left["completeRows"], 1);
        assert_eq!(left["topTie"], true);
        assert_eq!(left["support"][0]["grade"], "exact");
        assert_eq!(left["support"][0]["distance"], serde_json::Value::Null);
        assert_eq!(
            left["support"][1],
            serde_json::json!({
                "grade": "generalized",
                "distance": 1,
                "weight": "1",
                "sources": [{ "subject": "{trips}", "concept": "[lobby]->[north]->[left]", "count": "1" }],
                "alignments": [{ "question": "[hall]", "caseValue": "[lobby]" }]
            })
        );
        assert_eq!(view["possibilities"][1]["probabilityText"], "5/12");
        assert_eq!(session.inspect("{nowhere}"), Err("operand is not part of one linked Answer".to_owned()));
    }

    #[test]
    fn run_returns_the_canonical_result_without_a_graph() {
        let mut session = SessionCore::default();
        assert_eq!(session.run("[cat]->[purrs]"), Ok("[cat]->[purrs]".to_owned()));
        assert_eq!(session.run("{memory} = []"), Ok("[]".to_owned()));
        assert!(session.run("[cat]->").is_err());
        assert!(session.current.is_none(), "run leaves the workbench's current result alone");
    }

    #[test]
    fn perform_reports_whether_a_command_produced_a_concept() {
        let mut session = SessionCore::default();
        assert_eq!(session.perform("{memory} ~= [cat]->[purrs]"), Ok(true));
        assert_eq!(session.perform("{memory} @ [dog]->{sound}"), Ok(false));
        assert_eq!(session.perform("{memory} @ [cat]->{sound}"), Ok(true));
        assert_eq!(session.run("${sound}"), Ok("[purrs]".to_owned()));
        assert!(session.perform("[cat]->").is_err());
        assert!(session.current.is_none(), "perform leaves the workbench's current result alone");
    }

    #[test]
    fn partitions_divide_the_session_memory_without_changing_answers() {
        let mut whole = PangineSession::new();
        let mut divided = PangineSession::new();
        assert!(divided.set_partitions(3));
        assert!(!divided.set_partitions(0));
        assert_eq!(divided.partition_count(), 3);
        for session in [&mut whole, &mut divided] {
            for statement in [
                "{world} ~= [morning]->[birds]",
                "{world} ~= [morning]->[birds]",
                "{world} ~= [morning]->[traffic]",
                "{world} ~= [evening]->[crickets]",
                "{world} @ {time}->{sound}",
            ] {
                session.core.run(statement).unwrap();
            }
        }
        assert_eq!(divided.core.inspect("{time}->{sound}"), whole.core.inspect("{time}->{sound}"));

        let morning = divided.partition_of("[morning]->[birds]").unwrap().expect("a Concept routes to a partition");
        assert_eq!(divided.partition_of("[morning]->[traffic]").unwrap(), Some(morning));
        assert_ne!(divided.partition_of("[evening]->[crickets]").unwrap(), Some(morning));
        assert_eq!(divided.partition_of("[]").unwrap(), None);
        assert!(divided.drop_partition(morning));
        assert!(!divided.drop_partition(3));
        assert_eq!(divided.core.run("{world} @ {time}->{sound}"), Ok("[evening]->[crickets]".to_owned()));
        let view: serde_json::Value = serde_json::from_str(&divided.core.execute("partitions").unwrap()).unwrap();
        assert_eq!(view["consoleLines"][0], "  3 partitions");
    }

    #[test]
    fn graph_contains_only_the_current_command_output() {
        let mut session = SessionCore::default();
        session.execute("[cat][eats]").unwrap();
        let json = session.execute("[dog]->[runs]").unwrap();
        let view: serde_json::Value = serde_json::from_str(&json).unwrap();
        let nodes = view["nodes"].as_array().unwrap();

        assert!(nodes.iter().any(|node| node["canonical"] == "[dog]"));
        assert!(nodes.iter().any(|node| node["canonical"] == "[runs]"));
        assert!(nodes.iter().any(|node| node["canonical"] == "[dog]->[runs]"));
        assert!(!nodes.iter().any(|node| node["canonical"] == "[cat]"));
        assert!(!nodes.iter().any(|node| node["canonical"] == "[eats]"));
        assert!(!nodes.iter().any(|node| node["canonical"] == "[cat][eats]"));
    }

    #[test]
    fn graph_exposes_entity_and_schema_variable_node_kinds() {
        let mut session = SessionCore::default();
        let json = session.execute("(<Tom>->[parent]-><Joe>)(<?e1>->[?r1]-><?e2>)").unwrap();
        let view: serde_json::Value = serde_json::from_str(&json).unwrap();
        let nodes = view["nodes"].as_array().unwrap();

        assert!(nodes.iter().any(|node| node["kind"] == "entity" && node["label"] == "Tom" && node["canonical"] == "<Tom>"));
        assert!(nodes.iter().any(|node| node["kind"] == "entityVar" && node["label"] == "e1" && node["canonical"] == "<?e1>"));
        assert!(nodes.iter().any(|node| node["kind"] == "vocabVar" && node["label"] == "r1" && node["canonical"] == "[?r1]"));
    }

    #[test]
    fn consolidate_and_schemas_expose_induced_level1_and_level2_rules() {
        let mut session = SessionCore::default();
        for (domain_idx, (prim, sec)) in [("pipe", "bypass"), ("flow", "leap")].into_iter().enumerate() {
            for i in 0..4 {
                session
                    .run(&format!(
                        "{{cases}} ~= (<a{domain_idx}_{i}_0>->[{prim}]-><a{domain_idx}_{i}_1>)(<a{domain_idx}_{i}_1>->[{prim}]-><a{domain_idx}_{i}_2>)(<a{domain_idx}_{i}_2>->[{prim}]-><a{domain_idx}_{i}_0>)(<a{domain_idx}_{i}_0>->[role]->[loop])"
                    ))
                    .unwrap();
                session
                    .run(&format!(
                        "{{cases}} ~= (<b{domain_idx}_{i}_0>->[{prim}]-><b{domain_idx}_{i}_1>)(<b{domain_idx}_{i}_1>->[{sec}]-><b{domain_idx}_{i}_2>)(<b{domain_idx}_{i}_0>->[role]->[chain])"
                    ))
                    .unwrap();
            }
        }
        session.execute("consolidate {cases}").unwrap();
        let schemas: serde_json::Value = serde_json::from_str(&session.schemas("{cases}").unwrap()).unwrap();
        let schemas = schemas.as_array().unwrap();
        assert!(schemas.iter().any(|schema| schema["tier"] == "L1"));
        assert!(schemas.iter().any(|schema| schema["tier"] == "L2" && schema["concept"].as_str().unwrap().contains("[?r0]")));

        session.run("{cases} @~ (<q0>->[wire]-><q1>)(<q1>->[wire]-><q2>)(<q2>->[wire]-><q0>)(<q0>->[role]->{out})").unwrap();
        let inspected: serde_json::Value = serde_json::from_str(&session.inspect("{out}").unwrap()).unwrap();
        assert_eq!(inspected["possibilities"][0]["value"], "[loop]");
        assert_eq!(inspected["possibilities"][0]["support"][0]["grade"], "schema_l2");
        assert!(inspected["possibilities"][0]["support"][0]["schema"].as_str().unwrap().contains("[?r0]"));
        assert_eq!(inspected["noveltyProbabilityText"], "0");
    }

    #[test]
    fn bipolar_inspect_and_conservative_choice_expose_epistemic_diagnostics() {
        let mut session = SessionCore::default();
        for _ in 0..18 {
            session.run("{arms} ~= [k]->[steady]").unwrap();
        }
        for _ in 0..2 {
            session.run("{arms} ~- [k]->[steady]").unwrap();
        }
        for _ in 0..6 {
            session.run("{arms} ~= [k]->[small]").unwrap();
        }
        for _ in 0..4 {
            session.run("{arms} ~= [k]->[split]").unwrap();
            session.run("{arms} ~- [k]->[split]").unwrap();
        }
        session.run("{arms} @ [k]->{pick}").unwrap();

        let inspected: serde_json::Value = serde_json::from_str(&session.inspect("{pick}").unwrap()).unwrap();
        assert_eq!(inspected["isBipolar"], true);
        let list = inspected["possibilities"].as_array().unwrap();
        assert_eq!(list[0]["value"], "[small]");
        assert_eq!(list[0]["pos"], "6");
        assert_eq!(list[0]["neg"], "0");
        assert_eq!(list[0]["status"], "supported");
        assert_eq!(list[0]["probabilityText"], "7/8");

        let steady = list.iter().find(|item| item["value"] == "[steady]").unwrap();
        assert_eq!(steady["pos"], "18");
        assert_eq!(steady["neg"], "2");
        assert_eq!(steady["status"], "supported");
        assert!(steady["wilsonLcb"].as_f64().unwrap() > list[0]["wilsonLcb"].as_f64().unwrap());

        let split = list.iter().find(|item| item["value"] == "[split]").unwrap();
        assert_eq!(split["pos"], "4");
        assert_eq!(split["neg"], "4");
        assert_eq!(split["status"], "conflicted");
        assert_eq!(split["support"][0]["sources"][0]["pos"], "4");
        assert_eq!(split["support"][0]["sources"][0]["neg"], "4");

        // Beta mean (`^`) picks [small] (7/8 = 0.875); conservative Wilson LCB picks [steady] (~0.699).
        assert_eq!(session.choose_conservative("{pick}", 1.96).unwrap(), "[steady]");
        assert_eq!(session.run("^{pick}").unwrap(), "[small]");
    }

    #[test]
    fn hierarchical_chunk_and_motifs_expose_bic_motifs_and_provenance() {
        let mut session = SessionCore::default();
        for i in 0..4 {
            session
                .run(&format!(
                    "{{chem}} ~= (<a{i}>->[elem]->[N])(<a{i}>->[bond]-><b{i}>)(<b{i}>->[elem]->[O])(<a{i}>->[bond]-><c{i}>)(<c{i}>->[elem]->[O])(<a{i}>->[class]->[active])"
                ))
                .unwrap();
            session
                .run(&format!(
                    "{{chem}} ~= (<d{i}>->[elem]->[C])(<d{i}>->[bond]-><e{i}>)(<e{i}>->[elem]->[C])(<d{i}>->[bond]-><f{i}>)(<f{i}>->[elem]->[H])(<d{i}>->[class]->[inert])"
                ))
                .unwrap();
        }
        let chunk_out: serde_json::Value = serde_json::from_str(&session.execute("chunk {chem} [class]").unwrap()).unwrap();
        assert!(chunk_out["consoleLines"][0].as_str().unwrap().contains("chunked {chem}"));
        let motifs: serde_json::Value = serde_json::from_str(&session.motifs("{chem}").unwrap()).unwrap();
        assert!(!motifs.as_array().unwrap().is_empty());

        session
            .run("{chem} @~ (<q0>->[elem]->[N])(<q0>->[bond]-><q1>)(<q1>->[elem]->[O])(<q0>->[bond]-><q2>)(<q2>->[elem]->[O])(<q0>->[class]->{out})")
            .unwrap();
        let inspected: serde_json::Value = serde_json::from_str(&session.inspect("{out}").unwrap()).unwrap();
        assert_eq!(inspected["possibilities"][0]["value"], "[active]");
        assert!(!inspected["possibilities"][0]["support"][0]["sources"].as_array().unwrap().is_empty());
    }
}

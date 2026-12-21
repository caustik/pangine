//! The interactive console, its help text, and diagnostic output lines.

use super::{format::format_x_coefficient, ChunkConfig, CompletionGrade, ConceptId, ConceptKind, Pangine, SchemaTier};
use crate::Relevance;
use std::io::{self, Write};

const DEBUG_CONSOLE_HELP: &str = "\
Commands:
  help, h          Show this help
  inspect operand  Show linked values, their probabilities, and their sources
  consolidate {m}  Induce Level-1 and Level-2 Concept schemas for memory {m}
  consolidate {m} [r] Scope schema consolidation to target relation(s) [r]
  chunk {m} [r]    Opt-in two-pass BIC hierarchical motif chunking for {m}
  motifs {m}       List the Pass-1 BIC Motif Concepts cached for memory {m}
  schemas {m}      List the consolidated schemas cached for memory {m}
  seed n           Restart the generator that ^~ draws from at seed n
  partitions [n]   Show the partitions, or divide remembered experience among n
  drop partition k Lose partition k and the experience it holds
  quit, q          Exit the command-line console

Concept syntax:
  []                         No Concept
  [name]                     Named vocabulary Concept
  [\"escaped text\"]           Named Concept with escaped text
  <name>                     Entity Concept (matches 1-to-1 across cases)
  <\"escaped text\">           Entity Concept with escaped text
  <?name>                    Entity schema variable
  [?name]                    Vocabulary schema variable
  {name}                     Percept reference
  {\"escaped text\"}           Percept reference with escaped text
  (expression)               Make one complete surrounding operand
  [A][B]                     Union
  [A]*[B]                    Merge unordered Concept members
  [A]/[B]                    Merge with inverted [B]
  ![A]                       Inversion
  [A]->[B]->[C]              Ordered composition
  x2[A]x3[B]                 Signed evidence counts

Percept operations:
  {name} = expression      Assign
  {name} += expression     Union addition
  {name} -= expression     Union subtraction
  {name} *= expression     Merge unordered Concept members
  {name} /= expression     Inverse merge
  {name} ~= expression     Capture one experience
  {name} ~- expression     Capture one refuting experience
  subject @ expression       Complete a Concept; return rows and bind holes
  {source} @ expression    Complete one retained Percept source
  {*} @ expression         Complete the global Percept's Concepts
  {a}{b} @ expression   Complete several retained sources together
  subject @~ expression      Graded: compose parts, generalize from cases
  A structural subject keeps embedded Percepts as data. Use $ to evaluate them.
  &operand                   Return the shared answer shape for linked Percepts
  $operand                   Read Percepts without changing their shared answer
  {target} @+= {evidence} Add matching evidence to a linked Answer
  {target} @-= {evidence} Subtract matching evidence from a linked Answer
  ${*}                     Inspect all live ordinary Concepts

Experience:
  {input} = [purrs]
  {memory} ~= [cat]->{input}
  Evaluates assigned Percepts in the complete input, then records the grounded
  result as one experience owned by {memory}. Percepts populated by experience
  remain references. Repeating an equal Concept adds one to that member's
  evidence count. Questions derive recursive matches without multiplying one
  experience by match routes.

Scripts:
  expression; expression    Multiple statements
  // line comment            C++-style comment
  /* block comment */        C-style comment

Relevance and choice:
  Coefficients count evidence. A value's probability is its share of the
  positive evidence among the alternatives, so x2[tea]x3[coffee] reads as tea
  2/5 and coffee 3/5. Evidence at or below zero has probability 0. A row joined
  from separate experiences weighs the product of their counts. A graded @~
  answer interpolates its probabilities from exact rows toward composed ones,
  then toward single cases that differ from the question in a few names.
  Evidence that @+= or @-= imports from a graded answer keeps its grade, and a
  graded answer cannot itself be adjusted.

  ^operand chooses the most probable current result. For output Percepts from
  one question, it removes incompatible answers and refreshes every linked
  output. Several output Percepts in one operand are chosen together.

  ^~operand draws a result instead, with probability equal to its share, and
  collapses the answer the same way. Each engine draws from its own seeded
  generator, so a new console starting from seed 0 repeats its draws exactly.

  {choice} = x2[tea]x3[coffee]
  ^{choice}             returns [coffee]
  ^~{choice}            returns [tea] with probability 2/5
  ^({animal}->{food}) chooses one complete animal-food pair

  Exact ties use the earliest canonical Concept spelling. If no entry has
  positive evidence, ^ and ^~ return []. Zero counts disappear when their
  Concept is built and are not decision candidates.
";

// Interactive console and diagnostic lines.
impl Pangine {
    /// Formats relevance entries as individual debug-console lines.
    pub fn debug_console_lines(&self, concept: Option<&ConceptId>) -> Vec<String> {
        // Historical anchor:
        // 1.x/pangine/src/pangine/common/pae_pangine.cpp:1311
        let Some(concept) = concept.filter(|concept| self.owns(concept)) else {
            return vec!["  []".to_owned()];
        };

        // A raw Percept reference remains a reference in console presentation;
        // `$` is still the explicit value evaluation operation.
        let entries = self.sorted_relevance_entries(self.relevance_entries(concept).unwrap_or_default());
        entries.into_iter().map(|(relevance, concept)| self.format_debug_console_line(relevance, &concept)).collect()
    }

    fn debug_answer_inspection_lines(&mut self, operand: &str) -> Result<Vec<String>, String> {
        if operand.is_empty() {
            return Err("inspect expects one linked Answer operand".to_owned());
        }

        let concept =
            self.reference_concept(operand).map_err(|error| error.to_string())?.ok_or_else(|| "inspect expects one linked Answer operand".to_owned())?;
        let answer = self.answer_view(&concept).ok_or_else(|| "operand is not part of one linked Answer".to_owned())?;
        let possibilities = answer.possibilities(self).ok_or_else(|| "linked Answer could not be inspected".to_owned())?;
        if possibilities.is_empty() {
            return Ok(vec!["  no possibilities".to_owned()]);
        }

        let is_bipolar = answer.is_bipolar();
        let mut lines = Vec::new();
        for possibility in &possibilities {
            let marker = if possibility.is_top_tie() { '*' } else { ' ' };
            let rows = possibility.complete_rows();
            let row_label = if rows == 1 { "row" } else { "rows" };
            let value = self.format_concept(possibility.value(), false);
            let probability = possibility.probability();
            if is_bipolar {
                let ev = possibility.evidence();
                let status = ev.status();
                lines.push(format!("  {marker} +{}/-{}, p={probability} ({status}), {rows} {row_label}: {value}", ev.pos(), ev.neg()));
            } else {
                lines.push(format!("  {marker} {:+}, p={probability}, {rows} {row_label}: {value}", possibility.strength().count()));
            }

            let mut support = possibility
                .support()
                .iter()
                .map(|support| {
                    let sources = support
                        .sources()
                        .iter()
                        .map(|source| {
                            let subject = self.format_concept(source.subject(), false);
                            let concept_text = self.format_concept(source.concept(), false);
                            let member = if is_bipolar {
                                format!("{} {concept_text}", source.evidence())
                            } else {
                                self.format_debug_console_member(source.relevance(), source.concept())
                            };
                            (subject, concept_text, member)
                        })
                        .collect::<Vec<_>>();
                    let mut alignments = support
                        .alignments()
                        .iter()
                        .map(|alignment| (self.format_concept(alignment.question(), false), self.format_concept(alignment.case_value(), false)))
                        .collect::<Vec<_>>();
                    alignments.sort();
                    alignments.dedup();
                    let schema = support.schema().map(|schema| self.format_concept(schema, false));
                    (support.grade(), sources, support.weight().count(), support.evidence(), alignments, schema)
                })
                .collect::<Vec<_>>();
            support.sort();

            for (grade, sources, weight, support_ev, alignments, schema) in support {
                let label = match grade {
                    CompletionGrade::Exact => String::new(),
                    CompletionGrade::Composed => " composed".to_owned(),
                    CompletionGrade::SchemaL1 { unmatched_clauses: 0, .. } => " via L1 schema".to_owned(),
                    CompletionGrade::SchemaL1 { unmatched_clauses, .. } => format!(" via L1 schema ({unmatched_clauses} unmatched)"),
                    CompletionGrade::Generalized { distance } => format!(" at distance {distance}"),
                    CompletionGrade::ConcretePartial { unmatched_rels, unmatched_clauses } => {
                        format!(" partial ({unmatched_rels} rels, {unmatched_clauses} clauses unmatched)")
                    }
                    CompletionGrade::SchemaL2 { unmatched_clauses: 0, .. } => " via L2 schema".to_owned(),
                    CompletionGrade::SchemaL2 { unmatched_clauses, .. } => format!(" via L2 schema ({unmatched_clauses} unmatched)"),
                    CompletionGrade::GlobalBackoff => " from memory prior".to_owned(),
                };
                let weight_label = if is_bipolar { format!("+{}/-{}", support_ev.pos(), support_ev.neg()) } else { format!("{weight:+}") };
                if let [(subject, source, _)] = sources.as_slice() {
                    lines.push(format!("      {weight_label}{label} from {subject}: {source}"));
                } else {
                    lines.push(format!("      {weight_label}{label} from {} sources:", sources.len()));
                    for (subject, _, member) in sources {
                        lines.push(format!("        {subject}: {member}"));
                    }
                }
                if let Some(schema) = schema {
                    lines.push(format!("        schema: {schema}"));
                }
                if !alignments.is_empty() {
                    let pairs = alignments.into_iter().map(|(question, case_value)| format!("{question}~{case_value}")).collect::<Vec<_>>().join(", ");
                    lines.push(format!("        aligned: {pairs}"));
                }
            }
        }
        let has_global_backoff = possibilities.iter().any(|p| p.support().iter().any(|s| s.grade() == CompletionGrade::GlobalBackoff));
        if has_global_backoff {
            if let Some(novel) = answer.novelty_probability(self).filter(|p| !p.is_zero()) {
                lines.push(format!("    (novel), p={novel}"));
            }
        }
        Ok(lines)
    }

    fn debug_console_seed(&mut self, operand: &str) -> Result<(), String> {
        let seed = operand.trim_end().parse().map_err(|_| format!("seed expects one whole number from 0 to {}", u64::MAX))?;
        self.set_sample_seed(seed);
        Ok(())
    }

    fn debug_console_partitions(&mut self, operand: &str) -> Result<Vec<String>, String> {
        let operand = operand.trim_end();
        if !operand.is_empty() {
            let count = operand.parse().ok().filter(|count| *count > 0).ok_or_else(|| "partitions expects a whole number of at least 1".to_owned())?;
            self.set_partitions(count);
        }
        Ok(self.debug_partition_lines())
    }

    fn debug_console_drop_partition(&mut self, operand: &str) -> Result<Vec<String>, String> {
        let count = self.partition_count();
        let expected = || {
            if count > 1 {
                format!("drop partition expects a partition number from 0 to {}", count - 1)
            } else {
                "only divided memory has a partition to lose; use partitions n first".to_owned()
            }
        };
        let index = debug_console_command_operand(operand, "partition").and_then(|index| index.trim_end().parse().ok()).ok_or_else(expected)?;
        if !self.drop_partition(index) {
            return Err(expected());
        }
        Ok(self.debug_partition_lines())
    }

    // Lists the partitions and how many distinct experiences each memory
    // holds in each one.
    fn debug_partition_lines(&mut self) -> Vec<String> {
        let contents = self.partition_contents();
        let mut lines = vec![if contents.len() == 1 { "  1 partition".to_owned() } else { format!("  {} partitions", contents.len()) }];
        for (index, memories) in contents.iter().enumerate() {
            let held = memories
                .iter()
                .map(|(memory, experiences)| {
                    let spelling = self.percepts.get(memory).map_or_else(|| format!("{{{memory}}}"), |percept| self.format_concept(percept, false));
                    format!("{spelling} {experiences} {}", if *experiences == 1 { "experience" } else { "experiences" })
                })
                .collect::<Vec<_>>();
            let held = if held.is_empty() { "no remembered experience".to_owned() } else { held.join(", ") };
            lines.push(format!("  partition {index}: {held}"));
        }
        lines
    }

    fn debug_console_consolidate(&mut self, operand: &str) -> Result<Vec<String>, String> {
        let (percept, target_relations) = self.debug_console_memory_and_relations(operand, "consolidate")?;
        let summary = if target_relations.is_empty() { self.consolidate(&percept) } else { self.consolidate_relations(&percept, &target_relations) }
            .ok_or_else(|| "consolidate expects one mutable Percept memory and optional relation names".to_owned())?;
        let name = self.format_concept(&percept, false);
        Ok(vec![format!(
            "  consolidated {name}: {} L1, {} L2 schemas from {} experiences ({} {})",
            summary.level1_schemas(),
            summary.level2_schemas(),
            summary.concrete_experiences(),
            summary.output_groups(),
            if summary.output_groups() == 1 { "group" } else { "groups" }
        )])
    }

    fn debug_console_chunk(&mut self, operand: &str) -> Result<Vec<String>, String> {
        let (percept, target_relations) = self.debug_console_memory_and_relations(operand, "chunk")?;
        let summary = self
            .consolidate_hierarchical(&percept, &target_relations, ChunkConfig::default())
            .ok_or_else(|| "chunk expects one mutable Percept memory and optional relation names".to_owned())?;
        let name = self.format_concept(&percept, false);
        Ok(vec![format!(
            "  chunked {name}: {} motifs, {} L1, {} L2 schemas from {} experiences ({} {})",
            summary.motifs_discovered(),
            summary.level1_schemas(),
            summary.level2_schemas(),
            summary.concrete_experiences(),
            summary.output_groups(),
            if summary.output_groups() == 1 { "group" } else { "groups" }
        )])
    }

    fn debug_console_motifs(&mut self, operand: &str) -> Result<Vec<String>, String> {
        let percept = self.debug_console_memory_percept(operand, "motifs")?;
        let motifs = self.motifs(&percept);
        if motifs.is_empty() {
            return Ok(vec!["  no motifs".to_owned()]);
        }
        let mut lines = Vec::with_capacity(motifs.len());
        for motif in motifs {
            let label = self.format_concept(motif.label(), false);
            let mut outcomes = motif.outcome_support().iter().map(|(outcome, count)| (self.format_concept(outcome, false), *count)).collect::<Vec<_>>();
            outcomes.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
            let breakdown = outcomes.into_iter().map(|(label, count)| format!("{label}:{count}")).collect::<Vec<_>>().join(", ");
            let concept = self.format_concept(motif.concept(), false);
            lines.push(format!(
                "  {label} [rel=[{}] graphs={} ({breakdown}) bic={:.2}] {concept}",
                motif.target_relation(),
                motif.graph_support(),
                motif.bic_score()
            ));
        }
        Ok(lines)
    }

    fn debug_console_memory_and_relations(&mut self, operand: &str, command: &str) -> Result<(ConceptId, Vec<ConceptId>), String> {
        let operand = operand.trim();
        let err = || format!("{command} expects one mutable Percept memory and optional relation names");
        if operand.is_empty() {
            return Err(err());
        }
        let parsed = self.reference_concept(operand).map_err(|error| error.to_string())?.ok_or_else(err)?;
        if self.is_mutable_percept(&parsed) {
            return Ok((parsed, Vec::new()));
        }
        if !matches!(parsed.0.kind, ConceptKind::Unordered) {
            return Err(err());
        }
        let mut percept = None;
        let mut relations = Vec::new();
        for (member, relevance) in self.canonical_entries(&parsed.0.subconcepts) {
            if relevance != Relevance::DEFAULT {
                return Err(err());
            }
            if self.is_mutable_percept(&member) {
                if percept.is_some() {
                    return Err(err());
                }
                percept = Some(member);
            } else if self.get_name(&member).is_some() {
                relations.push(member);
            } else {
                return Err(err());
            }
        }
        let percept = percept.ok_or_else(err)?;
        Ok((percept, relations))
    }

    fn debug_console_schemas(&mut self, operand: &str) -> Result<Vec<String>, String> {
        let percept = self.debug_console_memory_percept(operand, "schemas")?;
        let schemas = self.schemas(&percept);
        if schemas.is_empty() {
            return Ok(vec!["  no schemas".to_owned()]);
        }
        let mut lines = Vec::with_capacity(schemas.len());
        for schema in schemas {
            let tier = match schema.tier() {
                SchemaTier::Level1 => "L1",
                SchemaTier::Level2 => "L2",
            };
            let mut outcomes = schema.outcome_support().iter().map(|(outcome, count)| (self.format_concept(outcome, false), *count)).collect::<Vec<_>>();
            outcomes.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
            let breakdown = outcomes.into_iter().map(|(label, count)| format!("{label}:{count}")).collect::<Vec<_>>().join(", ");
            let concept = self.format_concept(schema.concept(), false);
            lines.push(format!("  [{tier} support={} ({breakdown})] {concept}", schema.total_support()));
        }
        Ok(lines)
    }

    fn debug_console_memory_percept(&mut self, operand: &str, command: &str) -> Result<ConceptId, String> {
        let operand = operand.trim();
        if operand.is_empty() {
            return Err(format!("{command} expects one mutable Percept memory"));
        }
        let concept =
            self.reference_concept(operand).map_err(|error| error.to_string())?.ok_or_else(|| format!("{command} expects one mutable Percept memory"))?;
        if !self.is_mutable_percept(&concept) {
            return Err(format!("{command} expects one mutable Percept memory"));
        }
        Ok(concept)
    }

    /// Runs one console command: `help` or `h`, `inspect operand`,
    /// `consolidate {m}`, `schemas {m}`, `seed n`, `partitions` or
    /// `partitions n`, or `drop partition k`.
    ///
    /// Returns the lines the command prints, or its message when it fails.
    /// Returns none when `line` is not a console command, so the caller can run
    /// it as Pangine syntax. The interactive console and the pangine.com
    /// workbench share these commands.
    pub fn debug_console_command(&mut self, line: &str) -> Option<Result<Vec<String>, String>> {
        if let Some(help) = debug_console_help(line) {
            return Some(Ok(help.lines().map(str::to_owned).collect()));
        }
        if let Some(operand) = debug_console_command_operand(line, "inspect") {
            return Some(self.debug_answer_inspection_lines(operand));
        }
        if let Some(operand) = debug_console_command_operand(line, "consolidate") {
            return Some(self.debug_console_consolidate(operand));
        }
        if let Some(operand) = debug_console_command_operand(line, "chunk") {
            return Some(self.debug_console_chunk(operand));
        }
        if let Some(operand) = debug_console_command_operand(line, "motifs") {
            return Some(self.debug_console_motifs(operand));
        }
        if let Some(operand) = debug_console_command_operand(line, "schemas") {
            return Some(self.debug_console_schemas(operand));
        }
        if let Some(operand) = debug_console_command_operand(line, "partitions") {
            return Some(self.debug_console_partitions(operand));
        }
        if let Some(operand) = debug_console_command_operand(line, "drop") {
            return Some(self.debug_console_drop_partition(operand));
        }
        let operand = debug_console_command_operand(line, "seed")?;
        Some(self.debug_console_seed(operand).map(|()| Vec::new()))
    }

    /// Runs the interactive Pangine console on standard input and output.
    pub fn debug_console(&mut self) -> io::Result<()> {
        let stdin = io::stdin();
        let mut input = String::new();

        loop {
            print!("command> ");
            io::stdout().flush()?;

            input.clear();
            if stdin.read_line(&mut input)? == 0 {
                break;
            }

            let script = input.trim_end_matches(['\r', '\n']);

            if debug_console_quit(script) {
                break;
            }

            let output = match self.debug_console_command(script) {
                Some(output) => output,
                None => self.reference_concept(script).map(|concept| self.debug_console_lines(concept.as_ref())).map_err(|error| error.to_string()),
            };
            match output {
                Ok(lines) => {
                    for line in lines {
                        println!("{line}");
                    }
                }
                Err(error) => println!("  {error}"),
            }
        }

        Ok(())
    }

    fn format_debug_console_line(&self, relevance: Relevance, concept: &ConceptId) -> String {
        format!("  {}", self.format_debug_console_member(relevance, concept))
    }

    fn format_debug_console_member(&self, relevance: Relevance, concept: &ConceptId) -> String {
        let mut out = String::new();
        let count = relevance.count();
        let add_separator = count != 1 && count != -1;
        let wrap_concept = count != 1 && matches!(concept.0.kind, ConceptKind::Unordered | ConceptKind::Ordered { .. });

        if count == -1 {
            out.push('!');
        }

        if count != 1 && count != -1 {
            out.push_str(&format_x_coefficient(relevance));
        }

        if add_separator && !wrap_concept {
            out.push(' ');
        }

        if wrap_concept {
            out.push('(');
        }
        out.push_str(&self.format_concept(concept, false));
        if wrap_concept {
            out.push(')');
        }
        out
    }
}

fn debug_console_help(command: &str) -> Option<&'static str> {
    matches!(command, "h" | "help").then_some(DEBUG_CONSOLE_HELP)
}

// A console command is its name alone, or its name, whitespace, and an operand.
fn debug_console_command_operand<'a>(command: &'a str, name: &str) -> Option<&'a str> {
    let operand = command.strip_prefix(name)?;
    if operand.is_empty() {
        return Some(operand);
    }
    operand.chars().next().is_some_and(char::is_whitespace).then(|| operand.trim_start())
}

fn debug_console_quit(command: &str) -> bool {
    matches!(command, "q" | "quit")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_console_help_covers_current_language_surface() {
        let help = debug_console_help("help").unwrap();
        assert_eq!(debug_console_help("h"), Some(help));
        assert_eq!(debug_console_help("[help]"), None);
        for expected in [
            "inspect operand  Show linked values",
            "[]                         No Concept",
            "(expression)               Make one complete surrounding operand",
            "[A]*[B]                    Merge unordered Concept members",
            "[A]/[B]",
            "x2[A]x3[B]                 Signed evidence counts",
            "{name} ~= expression     Capture one experience",
            "{name} ~- expression     Capture one refuting experience",
            "subject @ expression       Complete a Concept",
            "{source} @ expression    Complete one retained Percept source",
            "{*} @ expression         Complete the global Percept's Concepts",
            "{a}{b} @ expression   Complete several retained sources together",
            "subject @~ expression      Graded: compose parts, generalize from cases",
            "seed n           Restart the generator that ^~ draws from",
            "partitions [n]   Show the partitions, or divide remembered experience among n",
            "drop partition k Lose partition k and the experience it holds",
            "^~{choice}            returns [tea] with probability 2/5",
            "imports from a graded answer keeps its grade",
            "&operand                   Return the shared answer shape",
            "{target} @+= {evidence} Add matching evidence",
            "{target} @-= {evidence} Subtract matching evidence",
            "${*}                     Inspect all live ordinary Concepts",
            "Repeating an equal Concept adds one to that member's",
            "x2[tea]x3[coffee] reads as tea",
            "^{choice}",
        ] {
            assert!(help.contains(expected), "missing help entry: {expected}");
        }
    }

    #[test]
    fn debug_console_commands_are_exact() {
        assert!(debug_console_quit("q"));
        assert!(debug_console_quit("quit"));
        assert!(!debug_console_quit("query"));
        assert!(!debug_console_quit("quitting"));
        assert_eq!(debug_console_command_operand("inspect {choice}", "inspect"), Some("{choice}"));
        assert_eq!(debug_console_command_operand("inspect\t{choice}", "inspect"), Some("{choice}"));
        assert_eq!(debug_console_command_operand("inspect", "inspect"), Some(""));
        assert_eq!(debug_console_command_operand("inspector {choice}", "inspect"), None);
        assert_eq!(debug_console_command_operand("[inspect]", "inspect"), None);
        assert_eq!(debug_console_command_operand("seed 7", "seed"), Some("7"));
        assert_eq!(debug_console_command_operand("seeds 7", "seed"), None);
    }

    #[test]
    fn console_commands_are_shared_and_other_lines_are_left_to_the_caller() {
        let mut pangine = Pangine::new();
        let help = pangine.debug_console_command("help").expect("help is a console command").expect("help prints");
        assert_eq!(help.first().map(String::as_str), Some("Commands:"));
        assert_eq!(help.join("\n") + "\n", DEBUG_CONSOLE_HELP);

        for script in ["{world} ~= [morning]->[birds]", "{world} ~= [morning]->[birds]", "{world} ~= [morning]->[traffic]", "{world} @ [morning]->{answer}"] {
            assert_eq!(pangine.debug_console_command(script), None, "{script} is Pangine syntax");
            pangine.reference_concept(script).unwrap();
        }
        assert_eq!(pangine.debug_console_command("inspect {answer}"), Some(pangine.debug_answer_inspection_lines("{answer}")));
        assert_eq!(pangine.debug_console_command("inspect {missing}"), Some(Err("operand is not part of one linked Answer".to_owned())));
        assert_eq!(pangine.debug_console_command("seed 7"), Some(Ok(Vec::new())));
        assert!(matches!(pangine.debug_console_command("seed seven"), Some(Err(_))));
        for line in ["quit", "q", "seeds 7", "inspector", "[help]"] {
            assert_eq!(pangine.debug_console_command(line), None, "{line} is not a shared console command");
        }
    }

    #[test]
    fn partition_commands_divide_memory_and_lose_a_partition() {
        let mut pangine = Pangine::new();
        for script in ["{world} ~= [morning]->[birds]", "{world} ~= [morning]->[birds]", "{world} ~= [morning]->[traffic]", "{world} ~= [evening]->[crickets]"]
        {
            pangine.reference_concept(script).unwrap();
        }
        let lines = |lines: &[&str]| Some(Ok(lines.iter().map(|line| (*line).to_owned()).collect::<Vec<_>>()));
        assert_eq!(pangine.debug_console_command("partitions"), lines(&["  1 partition", "  partition 0: {world} 3 experiences"]));
        assert_eq!(
            pangine.debug_console_command("partitions 3"),
            lines(&[
                "  3 partitions",
                "  partition 0: no remembered experience",
                "  partition 1: {world} 1 experience",
                "  partition 2: {world} 2 experiences"
            ])
        );
        assert_eq!(
            pangine.debug_console_command("drop partition 2"),
            lines(&[
                "  3 partitions",
                "  partition 0: no remembered experience",
                "  partition 1: {world} 1 experience",
                "  partition 2: no remembered experience"
            ])
        );
        let answer = pangine.reference_concept("{world} @ {time}->{sound}").unwrap().unwrap();
        assert_eq!(pangine.format_concept(&answer, false), "[evening]->[crickets]", "the lost partition held both morning experiences");

        let count_error = Some(Err("partitions expects a whole number of at least 1".to_owned()));
        assert_eq!(pangine.debug_console_command("partitions 0"), count_error);
        assert_eq!(pangine.debug_console_command("partitions three"), count_error);
        let index_error = Some(Err("drop partition expects a partition number from 0 to 2".to_owned()));
        for line in ["drop partition 3", "drop partition", "drop", "drop partitions 1"] {
            assert_eq!(pangine.debug_console_command(line), index_error, "{line}");
        }
        assert_eq!(pangine.debug_console_command("partitions 1"), lines(&["  1 partition", "  partition 0: {world} 1 experience"]));
        assert_eq!(
            pangine.debug_console_command("drop partition 0"),
            Some(Err("only divided memory has a partition to lose; use partitions n first".to_owned()))
        );
        for line in ["dropped", "partitionsX", "[drop]"] {
            assert_eq!(pangine.debug_console_command(line), None, "{line} is not a console command");
        }
    }

    #[test]
    fn the_seed_command_restarts_the_generator_that_sampling_draws_from() {
        let draws = |seed: Option<&str>| {
            let mut pangine = Pangine::new();
            if let Some(seed) = seed {
                pangine.debug_console_seed(seed).expect("a valid seed");
            }
            pangine.reference_concept("{choice} = x2[tea]x3[coffee]").unwrap();
            (0..24)
                .map(|_| {
                    let value = pangine.reference_concept("^~{choice}").unwrap().expect("a drawn value");
                    pangine.format_concept(&value, false)
                })
                .collect::<Vec<_>>()
        };

        assert_eq!(draws(Some("0")), draws(None), "a new engine starts from seed 0");
        assert_eq!(draws(Some("7")), draws(Some("7")));
        assert_ne!(draws(Some("7")), draws(None));

        let mut pangine = Pangine::new();
        let expected = Err(format!("seed expects one whole number from 0 to {}", u64::MAX));
        for operand in ["", "-1", "seven", "18446744073709551616"] {
            assert_eq!(pangine.debug_console_seed(operand), expected, "operand {operand:?}");
        }
        assert_eq!(pangine.debug_console_seed("18446744073709551615"), Ok(()));
        assert_eq!(pangine.debug_console_seed("7 "), Ok(()));
    }

    #[test]
    fn debug_console_inspection_reads_repeated_experience_as_probabilities() {
        let mut pangine = Pangine::new();
        for script in ["{world} ~= [morning]->[birds]", "{world} ~= [morning]->[birds]", "{world} ~= [morning]->[traffic]", "{world} @ [morning]->{answer}"] {
            assert!(pangine.reference_concept(script).unwrap().is_some(), "expected a Concept from {script}");
        }

        assert_eq!(
            pangine.debug_answer_inspection_lines("{answer}"),
            Ok(vec![
                "  * +2, p=2/3, 1 row: [birds]".to_owned(),
                "      +2 from {world}: [morning]->[birds]".to_owned(),
                "    +1, p=1/3, 1 row: [traffic]".to_owned(),
                "      +1 from {world}: [morning]->[traffic]".to_owned(),
            ])
        );
    }

    #[test]
    fn debug_console_inspection_lists_each_source_of_a_joined_row() {
        let mut pangine = Pangine::new();
        for script in [
            "{knowledge} ~= [Socrates]->[is-a]->[human]",
            "{knowledge} ~= [Socrates]->[is-a]->[human]",
            "{knowledge} ~= [human]->[is-a]->[mortal]",
            "{knowledge} @ ([Socrates]->[is-a]->{kind})({kind}->[is-a]->{conclusion})",
        ] {
            assert!(pangine.reference_concept(script).unwrap().is_some(), "expected a Concept from {script}");
        }

        assert_eq!(
            pangine.debug_answer_inspection_lines("{conclusion}"),
            Ok(vec![
                "  * +2, p=1, 1 row: [mortal]".to_owned(),
                "      +2 from 2 sources:".to_owned(),
                "        {knowledge}: x2([Socrates]->[is-a]->[human])".to_owned(),
                "        {knowledge}: [human]->[is-a]->[mortal]".to_owned(),
            ])
        );
    }

    #[test]
    fn debug_console_inspection_labels_rows_composed_from_parts_seen_separately() {
        let mut pangine = Pangine::new();
        for script in ["{closet} ~= ([top]->[red])([bottom]->[jeans])", "{closet} ~= [top]->[green]", "{closet} @~ ([top]->{shirt})([bottom]->{pants})"] {
            assert!(pangine.reference_concept(script).unwrap().is_some(), "expected a Concept from {script}");
        }

        assert_eq!(
            pangine.debug_answer_inspection_lines("{shirt}->{pants}"),
            Ok(vec![
                "  * +1, p=3/4, 1 row: [red]->[jeans]".to_owned(),
                "      +1 from {closet}: ([bottom]->[jeans])([top]->[red])".to_owned(),
                "    +1, p=1/4, 1 row: [green]->[jeans]".to_owned(),
                "      +1 composed from 2 sources:".to_owned(),
                "        {closet}: ([bottom]->[jeans])([top]->[red])".to_owned(),
                "        {closet}: [top]->[green]".to_owned(),
            ])
        );
    }

    #[test]
    fn debug_console_inspection_gives_the_distance_of_a_generalized_case() {
        let mut pangine = Pangine::new();
        for script in ["{games} ~= [x]->[_]->[o]->[c2]", "{games} ~= [x]->[_]->[_]->[c3]", "{games} @~ [x]->[_]->[o]->{move}"] {
            assert!(pangine.reference_concept(script).unwrap().is_some(), "expected a Concept from {script}");
        }

        assert_eq!(
            pangine.debug_answer_inspection_lines("{move}"),
            Ok(vec![
                "  * +1, p=3/4, 1 row: [c2]".to_owned(),
                "      +1 from {games}: [x]->[_]->[o]->[c2]".to_owned(),
                "    +1, p=1/4, 1 row: [c3]".to_owned(),
                "      +1 at distance 1 from {games}: [x]->[_]->[_]->[c3]".to_owned(),
                "        aligned: [o]~[_]".to_owned(),
            ])
        );
    }

    #[test]
    fn debug_console_inspection_labels_imported_evidence_by_its_grade() {
        let mut pangine = Pangine::new();
        for script in [
            "{options} ~= [hall]->[north]->[left]",
            "{options} ~= [hall]->[north]->[right]",
            "{trips} ~= [lobby]->[north]->[left]",
            "{options} @ [hall]->[north]->{way}",
            "{trips} @~ [hall]->[north]->{trip-way}",
            "{way} @+= {trip-way}",
        ] {
            assert!(pangine.reference_concept(script).unwrap().is_some(), "expected a Concept from {script}");
        }

        assert_eq!(
            pangine.debug_answer_inspection_lines("{way}"),
            Ok(vec![
                "  * +2, p=7/12, 1 row: [left]".to_owned(),
                "      +1 from {options}: [hall]->[north]->[left]".to_owned(),
                "      +1 at distance 1 from {trips}: [lobby]->[north]->[left]".to_owned(),
                "        aligned: [hall]~[lobby]".to_owned(),
                "    +1, p=5/12, 1 row: [right]".to_owned(),
                "      +1 from {options}: [hall]->[north]->[right]".to_owned(),
            ])
        );
    }

    #[test]
    fn debug_console_inspection_shows_values_rows_ties_and_complete_sources() {
        let mut pangine = Pangine::new();
        for script in [
            "{candidates} ~= [A]",
            "{candidates} ~= [B]",
            "{helpful} ~= [A]",
            "{failed} ~= [A]",
            "{failed} ~= [A]",
            "{candidates} @ {choice}",
            "{helpful} @ {helpful-choice}",
            "{choice} @+= {helpful-choice}",
            "{failed} @ {failed-choice}",
            "{choice} @-= {failed-choice}",
        ] {
            assert!(pangine.reference_concept(script).unwrap().is_some(), "expected a Concept from {script}");
        }

        assert_eq!(
            pangine.debug_answer_inspection_lines("{choice}"),
            Ok(vec![
                "  * +1, p=1, 1 row: [B]".to_owned(),
                "      +1 from {candidates}: [B]".to_owned(),
                "    +0, p=0, 1 row: [A]".to_owned(),
                "      +1 from {candidates}: [A]".to_owned(),
                "      -2 from {failed}: [A]".to_owned(),
                "      +1 from {helpful}: [A]".to_owned(),
            ])
        );
        assert_eq!(pangine.debug_answer_inspection_lines("{missing}"), Err("operand is not part of one linked Answer".to_owned()));
    }

    #[test]
    fn debug_console_consolidate_and_schemas_commands_work() {
        let mut pangine = Pangine::new();
        assert_eq!(pangine.debug_console_command("schemas {m}"), Some(Ok(vec!["  no schemas".to_owned()])));
        assert!(matches!(pangine.debug_console_command("consolidate [not-a-percept]"), Some(Err(_))));

        for i in 0..3 {
            pangine.reference_concept(&format!("{{m}} ~= (<a{i}>->[edge]-><b{i}>)(<b{i}>->[edge]-><a{i}>)(<a{i}>->[role]->[loop])")).unwrap();
            pangine.reference_concept(&format!("{{m}} ~= (<c{i}>->[edge]-><d{i}>)(<c{i}>->[role]->[chain])")).unwrap();
        }
        let summary_lines = pangine.debug_console_command("consolidate {m}").unwrap().expect("consolidate succeeds");
        assert!(summary_lines[0].contains("consolidated {m}:"), "{summary_lines:?}");
        let schema_lines = pangine.debug_console_command("schemas {m}").unwrap().expect("schemas list");
        assert!(!schema_lines.is_empty() && schema_lines[0].contains("[L1 support="), "{schema_lines:?}");

        pangine.reference_concept("{m} @~ (<q0>->[edge]-><q1>)(<q1>->[edge]-><q0>)(<q0>->[role]->{out})").unwrap();
        let inspected = pangine.debug_answer_inspection_lines("{out}").expect("inspect schema answer");
        assert!(inspected.iter().any(|line| line.contains("via L1 schema")), "{inspected:#?}");
        assert!(inspected.iter().any(|line| line.contains("schema:")), "{inspected:#?}");
    }

    #[test]
    fn debug_console_inspection_formats_bipolar_counts_and_status() {
        let mut pangine = Pangine::new();
        for _ in 0..9 {
            pangine.reference_concept("{m} ~= [err]->[rerun-unsandboxed]").unwrap();
        }
        pangine.reference_concept("{m} ~- [err]->[rerun-unsandboxed]").unwrap();
        for _ in 0..10 {
            pangine.reference_concept("{m} ~= [err]->[retry-sandboxed]").unwrap();
            pangine.reference_concept("{m} ~- [err]->[retry-sandboxed]").unwrap();
        }
        for _ in 0..5 {
            pangine.reference_concept("{m} ~- [err]->[stale-flag]").unwrap();
        }
        pangine.reference_concept("{m} @ [err]->{fix}").unwrap();

        assert_eq!(
            pangine.debug_answer_inspection_lines("{fix}"),
            Ok(vec![
                "  * +9/-1, p=5/6 (supported), 1 row: [rerun-unsandboxed]".to_owned(),
                "      +9/-1 from {m}: [err]->[rerun-unsandboxed]".to_owned(),
                "    +10/-10, p=1/2 (conflicted), 1 row: [retry-sandboxed]".to_owned(),
                "      +10/-10 from {m}: [err]->[retry-sandboxed]".to_owned(),
                "    +0/-5, p=1/7 (demoted), 1 row: [stale-flag]".to_owned(),
                "      +0/-5 from {m}: [err]->[stale-flag]".to_owned(),
            ])
        );
    }
}

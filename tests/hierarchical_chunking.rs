//! Integration tests for target-relation-scoped consolidation
//! (`consolidate_relations`), opt-in two-pass BIC hierarchical motif chunking
//! (`consolidate_hierarchical`, `motifs`), tethered provenance, multi-class
//! directed graphs, console commands, and partition invariance.

use pangine::{BipolarEvidence, ChunkConfig, Pangine};
use std::collections::BTreeMap;

fn run(pangine: &mut Pangine, script: &str) {
    pangine.reference_concept(script).unwrap_or_else(|error| panic!("script `{script}` failed: {error}"));
}

/// Builds a large uncropped symmetric molecular-like relational graph (~45-55 clauses):
/// two fused 6-carbon aromatic rings (10 aromatic carbons + 11 aromatic bonds)
/// plus either a nitro `-NO2` substituent (`mutagen = true`) or a methyl/hydroxy
/// substituent (`mutagen = false`) and optional extra carbon chain distractors.
fn large_ring_graph(id: usize, mutagen: bool, chain_len: usize, with_class: bool) -> String {
    let m = format!("m{id}");
    let mut clauses = Vec::new();

    // 10-atom naphthalene-like fused aromatic core:
    // Ring 1: 0-1-2-3-4-5-0, Ring 2: 4-5-6-7-8-9-4 (11 aromatic bonds).
    let mut atoms: Vec<&str> = vec!["C"; 10];
    let mut bonds: Vec<(usize, usize, &str)> = vec![
        (0, 1, "aromatic"),
        (1, 2, "aromatic"),
        (2, 3, "aromatic"),
        (3, 4, "aromatic"),
        (4, 5, "aromatic"),
        (5, 0, "aromatic"),
        (4, 6, "aromatic"),
        (6, 7, "aromatic"),
        (7, 8, "aromatic"),
        (8, 9, "aromatic"),
        (9, 5, "aromatic"),
    ];

    if mutagen {
        // Attach a nitro group (-NO2) to carbon 1: C1 -single- N10 (=double O11, -single O12).
        let n_idx = atoms.len();
        atoms.push("N");
        let o1 = atoms.len();
        atoms.push("O");
        let o2 = atoms.len();
        atoms.push("O");
        bonds.push((1, n_idx, "single"));
        bonds.push((n_idx, o1, "double"));
        bonds.push((n_idx, o2, "single"));
    } else {
        // Attach a benign -C-O substituent to carbon 1.
        let c_sub = atoms.len();
        atoms.push("C");
        let o_sub = atoms.len();
        atoms.push("O");
        bonds.push((1, c_sub, "single"));
        bonds.push((c_sub, o_sub, "single"));
    }

    // Add varying distractor alkane chain length to carbon 7 so graphs vary in size & structure.
    let mut prev = 7;
    for _ in 0..chain_len {
        let next = atoms.len();
        atoms.push("C");
        bonds.push((prev, next, "single"));
        prev = next;
    }

    for (u, el) in atoms.iter().enumerate() {
        clauses.push(format!("(<{m}>->[has]-><{m}_a{u}>)"));
        clauses.push(format!("(<{m}_a{u}>->[el]->[{el}])"));
    }
    for (u, v, bond) in bonds {
        clauses.push(format!("(<{m}_a{u}>->[{bond}]-><{m}_a{v}>)"));
    }
    if with_class {
        let label = if mutagen { "mutagen" } else { "benign" };
        clauses.push(format!("(<{m}>->[class]->[{label}])"));
    } else {
        clauses.push(format!("(<{m}>->[class]->{{out}})"));
    }
    clauses.concat()
}

#[test]
fn consolidate_relations_scopes_induction_and_preserves_scope_on_drop_partition() {
    let mut pangine = Pangine::new();
    for i in 0..4 {
        run(&mut pangine, &format!("{{m}} ~= (<a{i}>->[edge]-><b{i}>)(<b{i}>->[edge]-><a{i}>)(<a{i}>->[role]->[loop])(<a{i}>->[tier]->[high])"));
        run(&mut pangine, &format!("{{m}} ~= (<c{i}>->[edge]-><d{i}>)(<c{i}>->[role]->[chain])(<c{i}>->[tier]->[low])"));
    }

    let m = pangine.reference_percept("m");
    let role_rel = pangine.reference_concept("[role]").unwrap().unwrap();

    // Unscoped consolidate discovers both [role] and [tier] groups.
    let full = pangine.consolidate(&m).expect("unscoped consolidate");
    assert!(full.output_groups() >= 2, "expected both [role] and [tier] groups: {full:?}");

    // Reject empty or non-named target relation lists cleanly.
    assert!(pangine.consolidate_relations(&m, &[]).is_none());
    let entity = pangine.reference_concept("<not-a-relation>").unwrap().unwrap();
    assert!(pangine.consolidate_relations(&m, &[entity]).is_none());

    // Scoped consolidate_relations retains only [role] output schemas ([loop]/[chain] outcomes, never [high]/[low]).
    let scoped = pangine.consolidate_relations(&m, std::slice::from_ref(&role_rel)).expect("scoped consolidate");
    assert_eq!(scoped.output_groups(), 1);
    assert!(scoped.level1_schemas() >= 1);
    let schemas = pangine.schemas(&m);
    assert!(!schemas.is_empty());
    assert!(schemas.iter().all(|s| {
        s.outcome_support().keys().all(|out| {
            let label = pangine.format_concept(out, false);
            label == "[loop]" || label == "[chain]"
        })
    }));

    // Console `consolidate {m} [role]` matches API scoping.
    let cmd_lines = pangine.debug_console_command("consolidate {m} [role]").expect("consolidate command").expect("consolidate ok");
    assert!(cmd_lines[0].contains("(1 group)"), "{cmd_lines:?}");

    // Partition drop preserves the target-relation scope on surviving partitions.
    assert!(pangine.set_partitions(3));
    assert!(pangine.consolidate_relations(&m, std::slice::from_ref(&role_rel)).is_some());
    assert!(pangine.drop_partition(0));
    let after_drop = pangine.schemas(&m);
    assert!(after_drop.iter().all(|s| {
        s.outcome_support().keys().all(|out| {
            let label = pangine.format_concept(out, false);
            label == "[loop]" || label == "[chain]"
        })
    }));
}

#[test]
fn hierarchical_chunking_discovers_bic_motifs_compresses_large_symmetric_graphs_and_preserves_provenance() {
    let mut pangine = Pangine::new();
    let mut concrete_mutagen_spellings = std::collections::BTreeSet::new();
    let mut concrete_benign_spellings = std::collections::BTreeSet::new();

    for i in 0..10 {
        let mut_graph = large_ring_graph(i, true, i % 4, true);
        run(&mut pangine, &format!("{{mols}} ~= {mut_graph}"));
        let c = pangine.reference_concept(&mut_graph).unwrap().unwrap();
        concrete_mutagen_spellings.insert(pangine.format_concept(&c, false));

        let ben_graph = large_ring_graph(100 + i, false, i % 4, true);
        run(&mut pangine, &format!("{{mols}} ~= {ben_graph}"));
        let c = pangine.reference_concept(&ben_graph).unwrap().unwrap();
        concrete_benign_spellings.insert(pangine.format_concept(&c, false));
    }

    let mols = pangine.reference_percept("mols");
    let class_rel = pangine.reference_concept("[class]").unwrap().unwrap();
    let summary = pangine.consolidate_hierarchical(&mols, &[class_rel], ChunkConfig::default()).expect("hierarchical consolidation succeeds");

    assert_eq!(summary.concrete_experiences(), 20);
    assert_eq!(summary.output_groups(), 1);
    assert!(summary.motifs_discovered() >= 1, "expected BIC Pass-1 motifs: {summary:?}");
    assert!(summary.level1_schemas() >= 1, "expected Pass-3 compositional motif schemas: {summary:?}");

    // Pass-1 motifs are inspectable variable-bearing Concepts (including the nitro N star).
    let motifs = pangine.motifs(&mols);
    assert_eq!(motifs.len(), summary.motifs_discovered());
    assert!(motifs.iter().any(|motif| {
        let text = pangine.format_concept(motif.concept(), false);
        text.contains("<?a0>") && text.contains("[N]") && motif.bic_score() > 0.0
    }));

    // Pass-3 schemas are exposed through `schemas(&mols)` and reference `[motif]->[M...]`.
    let schemas = pangine.schemas(&mols);
    assert!(!schemas.is_empty());
    assert!(schemas.iter().any(|s| pangine.format_concept(s.concept(), false).contains("->[motif]->[M")));

    // Query fresh unseen large 50-clause mutagen and benign graphs via `@~`.
    let q_mut = large_ring_graph(900, true, 5, false);
    run(&mut pangine, &format!("{{mols}} @~ {q_mut}"));
    let out = pangine.reference_percept("out");
    let view = pangine.answer_view(&out).expect("hierarchical mutagen answer");
    let possibilities = view.possibilities(&mut pangine).expect("mutagen possibilities");
    assert_eq!(pangine.format_concept(possibilities[0].value(), false), "[mutagen]");
    assert!(possibilities[0].probability().as_f64() > 0.85, "expected confident mutagen prediction, got {}", possibilities[0].probability());

    // Full tethered provenance: every supporting source points to an original
    // uncropped concrete experience, and schema support points to a Pass-3 motif schema.
    let mut saw_motif_schema = false;
    for support in possibilities[0].support() {
        if let Some(schema) = support.schema() {
            if pangine.format_concept(schema, false).contains("->[motif]->[M") {
                saw_motif_schema = true;
            }
        }
        for source in support.sources() {
            let src_text = pangine.format_concept(source.concept(), false);
            assert!(concrete_mutagen_spellings.contains(&src_text), "expected tethered concrete mutagen experience, got {src_text}");
        }
    }
    assert!(saw_motif_schema, "expected Pass-3 motif schema provenance on top prediction");

    let q_ben = large_ring_graph(901, false, 5, false);
    run(&mut pangine, &format!("{{mols}} @~ {q_ben}"));
    let ben_pick = pangine.reference_concept("^{out}").unwrap().expect("benign choice");
    assert_eq!(pangine.format_concept(&ben_pick, false), "[benign]");

    // Console `chunk` and `motifs` commands work cleanly.
    let chunk_lines = pangine.debug_console_command("chunk {mols} [class]").expect("chunk command").expect("chunk ok");
    assert!(chunk_lines[0].contains("chunked {mols}:"), "{chunk_lines:?}");
    let motif_lines = pangine.debug_console_command("motifs {mols}").expect("motifs command").expect("motifs ok");
    assert!(motif_lines.iter().any(|line| line.contains("[M0]") && line.contains("bic=")), "{motif_lines:?}");

    // Mutating `{mols}` or calling `clear_schemas` invalidates both motifs and schemas.
    assert!(pangine.clear_schemas(&mols));
    assert!(pangine.motifs(&mols).is_empty());
    assert!(pangine.schemas(&mols).is_empty());
}

#[test]
fn hierarchical_chunking_supports_multiclass_directed_graphs_and_bipolar_evidence() {
    let mut pangine = Pangine::new();

    // 3-class directed graphs where edge orientation distinguishes [c0] (`A -> B`)
    // from [c1] (`B -> A`) vs [c2] (`C -> C`), plus one refuting `~-` observation.
    for i in 0..5 {
        run(
            &mut pangine,
            &format!("{{g}} ~= (<g{i}>->[has]-><g{i}_0>)(<g{i}>->[has]-><g{i}_1>)(<g{i}_0>->[kind]->[A])(<g{i}_1>->[kind]->[B])(<g{i}_0>->[calls]-><g{i}_1>)(<g{i}>->[class]->[c0])"),
        );
        run(
            &mut pangine,
            &format!("{{g}} ~= (<h{i}>->[has]-><h{i}_0>)(<h{i}>->[has]-><h{i}_1>)(<h{i}_0>->[kind]->[A])(<h{i}_1>->[kind]->[B])(<h{i}_1>->[calls]-><h{i}_0>)(<h{i}>->[class]->[c1])"),
        );
        run(
            &mut pangine,
            &format!("{{g}} ~= (<k{i}>->[has]-><k{i}_0>)(<k{i}>->[has]-><k{i}_1>)(<k{i}_0>->[kind]->[C])(<k{i}_1>->[kind]->[C])(<k{i}_0>->[calls]-><k{i}_1>)(<k{i}>->[class]->[c2])"),
        );
    }
    // Add one refuting `~-` observation on g0 so its tethered bipolar evidence is (1, 1).
    run(
        &mut pangine,
        "{g} ~- (<g0>->[has]-><g0_0>)(<g0>->[has]-><g0_1>)(<g0_0>->[kind]->[A])(<g0_1>->[kind]->[B])(<g0_0>->[calls]-><g0_1>)(<g0>->[class]->[c0])",
    );

    let g = pangine.reference_percept("g");
    let class_rel = pangine.reference_concept("[class]").unwrap().unwrap();
    let config = ChunkConfig::new().with_directed_edges(true).with_include_pairs(true);
    let summary = pangine.consolidate_hierarchical(&g, &[class_rel], config).expect("directed multiclass chunking");
    assert!(summary.motifs_discovered() >= 2, "expected directed motifs: {summary:?}");

    // Query each of the 3 directed classes cleanly.
    for (query_graph, expected) in [
        ("(<q0>->[has]-><q0_0>)(<q0>->[has]-><q0_1>)(<q0_0>->[kind]->[A])(<q0_1>->[kind]->[B])(<q0_0>->[calls]-><q0_1>)(<q0>->[class]->{out})", "[c0]"),
        ("(<q1>->[has]-><q1_0>)(<q1>->[has]-><q1_1>)(<q1_0>->[kind]->[A])(<q1_1>->[kind]->[B])(<q1_1>->[calls]-><q1_0>)(<q1>->[class]->{out})", "[c1]"),
        ("(<q2>->[has]-><q2_0>)(<q2>->[has]-><q2_1>)(<q2_0>->[kind]->[C])(<q2_1>->[kind]->[C])(<q2_0>->[calls]-><q2_1>)(<q2>->[class]->{out})", "[c2]"),
    ] {
        run(&mut pangine, &format!("{{g}} @~ {query_graph}"));
        let chosen = pangine.reference_concept("^{out}").unwrap().expect("directed class pick");
        assert_eq!(pangine.format_concept(&chosen, false), expected, "query {query_graph}");
    }

    // Verify tethered bipolar evidence (1, 1) on g0 survived through hierarchical matching!
    run(
        &mut pangine,
        "{g} @~ (<q0>->[has]-><q0_0>)(<q0>->[has]-><q0_1>)(<q0_0>->[kind]->[A])(<q0_1>->[kind]->[B])(<q0_0>->[calls]-><q0_1>)(<q0>->[class]->{out})",
    );
    let out = pangine.reference_percept("out");
    let view = pangine.answer_view(&out).expect("bipolar hierarchical answer");
    assert!(view.is_bipolar());
    let possibilities = view.possibilities(&mut pangine).expect("bipolar hierarchical possibilities");
    let c0 = possibilities.iter().find(|p| pangine.format_concept(p.value(), false) == "[c0]").expect("[c0] possibility");
    let saw_conflicted_g0 = c0
        .support()
        .iter()
        .flat_map(|s| s.sources())
        .any(|src| pangine.format_concept(src.concept(), false).contains("<g0>") && src.evidence() == BipolarEvidence::new(1, 1));
    assert!(saw_conflicted_g0, "expected tethered (1, 1) bipolar evidence on <g0>");
}

#[test]
fn hierarchical_chunking_and_queries_are_invariant_across_partitions_and_drop_partition() {
    #[derive(Debug, PartialEq)]
    struct Snapshot {
        motifs: Vec<(String, String, usize, usize, u64)>,
        schemas: Vec<(String, usize)>,
        mutagen_probs: BTreeMap<String, String>,
        benign_probs: BTreeMap<String, String>,
    }

    fn run_for_partitions(partitions: usize, divide_before: bool) -> Snapshot {
        let mut pangine = Pangine::new();
        if divide_before {
            assert!(pangine.set_partitions(partitions));
        }

        for i in 0..8 {
            run(&mut pangine, &format!("{{mols}} ~= {}", large_ring_graph(i, true, i % 3, true)));
            run(&mut pangine, &format!("{{mols}} ~= {}", large_ring_graph(100 + i, false, i % 3, true)));
        }

        if !divide_before {
            assert!(pangine.set_partitions(partitions));
        }

        let mols = pangine.reference_percept("mols");
        let class_rel = pangine.reference_concept("[class]").unwrap().unwrap();
        assert!(pangine.consolidate_hierarchical(&mols, &[class_rel], ChunkConfig::default()).is_some());

        let motifs = pangine
            .motifs(&mols)
            .into_iter()
            .map(|m| {
                (
                    pangine.format_concept(m.label(), false),
                    pangine.format_concept(m.concept(), false),
                    m.graph_support(),
                    m.total_occurrences(),
                    m.bic_score().to_bits(),
                )
            })
            .collect();
        let schemas = pangine.schemas(&mols).into_iter().map(|s| (pangine.format_concept(s.concept(), false), s.total_support())).collect();

        let mut query_probs = |mutagen: bool| -> BTreeMap<String, String> {
            run(&mut pangine, &format!("{{mols}} @~ {}", large_ring_graph(950 + usize::from(mutagen), mutagen, 2, false)));
            let out = pangine.reference_percept("out");
            let view = pangine.answer_view(&out).expect("answer view");
            view.possibilities(&mut pangine)
                .expect("possibilities")
                .into_iter()
                .map(|p| (pangine.format_concept(p.value(), false), p.probability().to_string()))
                .collect()
        };

        let mutagen_probs = query_probs(true);
        let benign_probs = query_probs(false);
        Snapshot { motifs, schemas, mutagen_probs, benign_probs }
    }

    let baseline = run_for_partitions(1, true);
    assert!(!baseline.motifs.is_empty());
    assert!(!baseline.schemas.is_empty());
    for partitions in [2, 3, 7] {
        assert_eq!(run_for_partitions(partitions, true), baseline, "divide before with {partitions} partitions");
        assert_eq!(run_for_partitions(partitions, false), baseline, "divide after with {partitions} partitions");
    }

    // Verify `drop_partition` automatically rebuilds the hierarchical index from surviving partitions.
    let mut pangine = Pangine::new();
    assert!(pangine.set_partitions(3));
    for i in 0..12 {
        run(&mut pangine, &format!("{{mols}} ~= {}", large_ring_graph(i, true, i % 3, true)));
        run(&mut pangine, &format!("{{mols}} ~= {}", large_ring_graph(100 + i, false, i % 3, true)));
    }
    let mols = pangine.reference_percept("mols");
    let class_rel = pangine.reference_concept("[class]").unwrap().unwrap();
    assert!(pangine.consolidate_hierarchical(&mols, &[class_rel], ChunkConfig::default()).is_some());
    assert!(pangine.drop_partition(1));
    assert!(!pangine.motifs(&mols).is_empty(), "hierarchical index should rebuild on surviving partitions");
    run(&mut pangine, &format!("{{mols}} @~ {}", large_ring_graph(999, true, 1, false)));
    let picked = pangine.reference_concept("^{out}").unwrap().expect("post-drop hierarchical choice");
    assert_eq!(pangine.format_concept(&picked, false), "[mutagen]");
}

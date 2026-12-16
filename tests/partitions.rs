//! Dividing remembered experience among partitions must not change any result
//! a program reads.

use pangine::Pangine;
use std::path::Path;

const PARTITIONS: [usize; 3] = [2, 3, 7];

#[test]
fn example_programs_print_the_same_results_with_divided_memory() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples");
    let mut programs = std::fs::read_dir(&examples)
        .expect("the examples directory")
        .map(|entry| entry.expect("an example").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "pae"))
        .collect::<Vec<_>>();
    programs.sort();
    assert!(programs.len() >= 4, "the example programs: {programs:?}");

    for program in programs {
        let script = std::fs::read_to_string(&program).expect("a readable example");
        let expected = transcript(&script, 1);
        for partitions in PARTITIONS {
            assert_eq!(transcript(&script, partitions), expected, "{} with {partitions} partitions", program.display());
        }
    }
}

#[test]
fn a_learning_loop_reads_the_same_with_divided_memory() {
    // The loop has the tic-tac-toe demo's shape. A position gains starting
    // evidence for its moves, every move asks exact and graded questions,
    // adjusts by them, and chooses or draws, and each outcome is remembered.
    let mut engines = std::iter::once(1)
        .chain(PARTITIONS)
        .map(|partitions| {
            let mut pangine = Pangine::new();
            assert!(pangine.set_partitions(partitions));
            pangine
        })
        .collect::<Vec<_>>();
    let mut state = 0x5EED;
    let positions = (0..10).map(|_| (0..9).map(|_| ["[me]", "[you]", "[_]"][next(&mut state) % 3]).collect::<Vec<_>>().join("->")).collect::<Vec<_>>();

    let mut choices = 0;
    for round in 0..80 {
        let position = &positions[next(&mut state) % positions.len()];
        if step(&mut engines, &format!("{{prior}} @ {position}->{{move}}")) == "[]" {
            for cell in 1..=9 {
                if next(&mut state).is_multiple_of(2) {
                    step(&mut engines, &format!("{{prior}} ~= {position}->[c{cell}]"));
                }
            }
            step(&mut engines, &format!("{{prior}} @ {position}->{{move}}"));
        }
        if step(&mut engines, &format!("{{won}} @~ {position}->{{won-move}}")) != "[]" {
            step(&mut engines, "{move} @+= {won-move}");
        }
        if step(&mut engines, &format!("{{lost}} @ {position}->{{lost-move}}")) != "[]" {
            step(&mut engines, "{move} @-= {lost-move}");
        }
        inspect(&mut engines, "{move}");

        let chosen = step(&mut engines, if round % 2 == 0 { "^{move}" } else { "^~{move}" });
        if chosen != "[]" {
            choices += 1;
            let outcome = if next(&mut state).is_multiple_of(3) { "lost" } else { "won" };
            step(&mut engines, &format!("{{{outcome}}} ~= {position}->{chosen}"));
        }
    }
    assert!(choices > 40, "the loop must keep choosing moves: {choices}");
    inspect(&mut engines, "{move}");
}

#[test]
fn entity_graded_answers_match_with_divided_memory() {
    let mut engines = std::iter::once(1)
        .chain(PARTITIONS)
        .map(|partitions| {
            let mut pangine = Pangine::new();
            assert!(pangine.set_partitions(partitions));
            pangine
        })
        .collect::<Vec<_>>();

    for statement in [
        "{cases} ~= (<Alice>->[parent]-><Bob>)(<Bob>->[parent]-><Carol>)(<Alice>->[role]->[elder])",
        "{cases} ~= (<Dave>->[parent]-><Eve>)(<Eve>->[parent]-><Frank>)(<Dave>->[role]->[elder])",
        "{cases} ~= (<Gina>->[mentor]-><Hank>)(<Hank>->[parent]-><Iris>)(<Gina>->[role]->[advisor])",
        "{cases} ~= (<Tom>->[parent]-><Joe>)(<Joe>->[parent]-><Max>)(<Tom>->[role]->[guardian])",
        "{cases} @~ (<Tom>->[parent]-><Joe>)(<Joe>->[parent]-><Max>)(<Tom>->[role]->{exact_and_iso})",
        "${exact_and_iso}",
        "^{exact_and_iso}",
        "{cases} @~ (<Neo>->[parent]-><Trin>)(<Trin>->[parent]-><Morph>)(<Neo>->[role]->{iso_and_vocab})",
        "${iso_and_vocab}",
        "^{iso_and_vocab}",
    ] {
        step(&mut engines, statement);
    }

    inspect(&mut engines, "{exact_and_iso}");
    inspect(&mut engines, "{iso_and_vocab}");
}

#[test]
fn partial_matching_and_consolidated_schemas_match_with_divided_memory() {
    let mut engines = std::iter::once(1)
        .chain(PARTITIONS)
        .map(|partitions| {
            let mut pangine = Pangine::new();
            assert!(pangine.set_partitions(partitions));
            pangine
        })
        .collect::<Vec<_>>();

    for (d_idx, (prim, sec)) in [("pipe", "bypass"), ("flow", "leap")].into_iter().enumerate() {
        for i in 0..4 {
            step(
                &mut engines,
                &format!(
                    "{{m}} ~= (<a{d_idx}_{i}_0>->[{prim}]-><a{d_idx}_{i}_1>)(<a{d_idx}_{i}_1>->[{prim}]-><a{d_idx}_{i}_2>)(<a{d_idx}_{i}_2>->[{prim}]-><a{d_idx}_{i}_0>)(<a{d_idx}_{i}_0>->[role]->[loop])"
                ),
            );
            step(
                &mut engines,
                &format!(
                    "{{m}} ~= (<b{d_idx}_{i}_0>->[{prim}]-><b{d_idx}_{i}_1>)(<b{d_idx}_{i}_1>->[{sec}]-><b{d_idx}_{i}_2>)(<b{d_idx}_{i}_0>->[role]->[chain])"
                ),
            );
        }
    }

    // Before consolidation: M4 partial matching with distractors matches identically across partitions.
    step(&mut engines, "{m} @~ (<q0>->[pipe]-><q1>)(<q1>->[pipe]-><q2>)(<q2>->[pipe]-><q0>)(<q1>->[noise]->[x])(<q0>->[role]->{partial_out})");
    step(&mut engines, "${partial_out}");
    inspect(&mut engines, "{partial_out}");

    // Consolidate via console command and verify identical schemas and M6 L1/L2 answers.
    let consolidate_outputs: Vec<_> = engines.iter_mut().map(|engine| engine.debug_console_command("consolidate {m}")).collect();
    assert!(consolidate_outputs.iter().all(|output| *output == consolidate_outputs[0]), "{consolidate_outputs:#?}");
    let schema_outputs: Vec<_> = engines.iter_mut().map(|engine| engine.debug_console_command("schemas {m}")).collect();
    assert!(schema_outputs.iter().all(|output| *output == schema_outputs[0]), "{schema_outputs:#?}");

    step(&mut engines, "{m} @~ (<q0>->[pipe]-><q1>)(<q1>->[pipe]-><q2>)(<q2>->[pipe]-><q0>)(<q1>->[noise]->[x])(<q0>->[role]->{l1_out})");
    step(&mut engines, "${l1_out}");
    inspect(&mut engines, "{l1_out}");

    step(&mut engines, "{m} @~ (<c0>->[wire]-><c1>)(<c1>->[wire]-><c2>)(<c2>->[wire]-><c0>)(<c0>->[role]->{l2_out})");
    step(&mut engines, "${l2_out}");
    inspect(&mut engines, "{l2_out}");

    // Dropping a partition rebuilds the surviving schemas identically to a fresh engine.
    let divided = &mut engines[1];
    assert!(divided.drop_partition(0));
    let mem = divided.reference_percept("m");
    let surviving_entries: Vec<(i64, String)> =
        divided.get_relevance_map(&mem).into_iter().map(|(rel, concept)| (rel.count(), divided.format_concept(&concept, false))).collect();
    let mut fresh = Pangine::new();
    for (count, concept) in surviving_entries {
        for _ in 0..count {
            fresh.reference_concept(&format!("{{m}} ~= {concept}")).unwrap();
        }
    }
    let fresh_mem = fresh.reference_percept("m");
    fresh.consolidate(&fresh_mem).unwrap();
    assert_eq!(divided.debug_console_command("schemas {m}"), fresh.debug_console_command("schemas {m}"));
    let q = "{m} @~ (<c0>->[wire]-><c1>)(<c1>->[wire]-><c2>)(<c2>->[wire]-><c0>)(<c0>->[role]->{after_drop})";
    divided.reference_concept(q).unwrap();
    fresh.reference_concept(q).unwrap();
    assert_eq!(divided.debug_console_command("inspect {after_drop}"), fresh.debug_console_command("inspect {after_drop}"));
}

#[test]
fn novelty_and_continuation_probabilities_match_with_divided_memory() {
    let mut engines = std::iter::once(1)
        .chain(PARTITIONS)
        .map(|partitions| {
            let mut pangine = Pangine::new();
            assert!(pangine.set_partitions(partitions));
            pangine
        })
        .collect::<Vec<_>>();

    for statement in [
        "{obs} ~= [obs]->[g0]-><s0>->[v0]",
        "{obs} ~= [obs]->[g0]-><s1>->[v0]",
        "{obs} ~= [obs]->[g0]-><s2>->[novel_1]",
        "{obs} ~= [obs]->[g1]-><s3>->[v1]",
        "{obs} ~= [obs]->[g1]-><s4>->[novel_2]",
        "{obs} @~ [obs]->[g0]-><q0>->{out}",
        "{trials} ~= [t]-><norm_0>-><a0>-><a0>->[yes]",
        "{trials} ~= [t]-><norm_0>-><a1>-><a1>->[yes]",
        "{trials} ~= [t]-><norm_1>-><a2>-><a2>->[yes]",
        "{trials} ~= [t]-><norm_1>-><a3>-><a3>->[yes]",
        "{trials} ~= [t]-><exc_0>-><a4>-><a4>->[no]",
        "{trials} ~= [t]-><exc_0>-><a5>-><a5>->[no]",
        "{trials} ~= [t]-><exc_0>-><a6>-><a6>->[no]",
        "{trials} ~= [t]-><exc_0>-><a7>-><a7>->[no]",
        "{trials} ~= [t]-><exc_0>-><a8>-><a8>->[no]",
        "{trials} ~= [t]-><exc_0>-><a9>-><a9>->[no]",
        "{trials} @~ [t]-><fresh_ctx>-><q1>-><q1>->{kn_out}",
    ] {
        step(&mut engines, statement);
    }

    let open_world_results: Vec<_> = engines
        .iter_mut()
        .map(|engine| {
            let out = engine.reference_percept("out");
            let view = engine.answer_view(&out).expect("linked obs answer");
            let dist = view.open_world_probabilities(engine).expect("open world dist");
            let seen: Vec<_> = dist.seen().iter().map(|(k, v)| (engine.format_concept(k, false), v.to_string())).collect();
            (seen, dist.novel().to_string())
        })
        .collect();
    assert!(open_world_results.iter().all(|r| *r == open_world_results[0]), "{open_world_results:#?}");
    assert_ne!(open_world_results[0].1, "0", "single-count outcomes reserve positive novelty mass");

    let kn_results: Vec<_> = engines
        .iter_mut()
        .map(|engine| {
            let kn_out = engine.reference_percept("kn_out");
            let fresh_ctx = engine.reference_entity("fresh_ctx");
            let view = engine.answer_view(&kn_out).expect("linked trials answer");
            let dist = view.continuation_probabilities(engine, &fresh_ctx).expect("continuation dist");
            let mut entries = dist.into_iter().map(|(k, v)| (engine.format_concept(&k, false), v.to_string())).collect::<Vec<_>>();
            entries.sort();
            entries
        })
        .collect();
    assert!(kn_results.iter().all(|r| *r == kn_results[0]), "{kn_results:#?}");
    // 2 normal contexts (100% yes) vs 1 exception context (100% no) -> exact 2/3 yes, 1/3 no.
    assert_eq!(kn_results[0], vec![("[no]".to_owned(), "1/3".to_owned()), ("[yes]".to_owned(), "2/3".to_owned())]);
}

// Runs a script and returns every statement with its result.
fn transcript(script: &str, partitions: usize) -> String {
    let mut pangine = Pangine::new();
    assert!(pangine.set_partitions(partitions));
    let mut details = Vec::new();
    pangine.parse_script_text_with_details(script, &mut details).expect("the example runs");
    String::from_utf8(details).expect("UTF-8 details")
}

// Runs one statement in every engine and returns the result they agree on.
fn step(engines: &mut [Pangine], statement: &str) -> String {
    let results = engines
        .iter_mut()
        .map(|pangine| {
            let value = pangine.reference_concept(statement).unwrap_or_else(|error| panic!("failed to run {statement:?}: {error}"));
            value.map_or_else(|| "[]".to_owned(), |value| pangine.format_concept(&value, false))
        })
        .collect::<Vec<_>>();
    assert!(results.iter().all(|result| *result == results[0]), "{statement}: {results:#?}");
    results[0].clone()
}

// Inspects one operand in every engine and checks that they agree.
fn inspect(engines: &mut [Pangine], operand: &str) {
    let outputs = engines.iter_mut().map(|pangine| pangine.debug_console_command(&format!("inspect {operand}"))).collect::<Vec<_>>();
    assert!(outputs.iter().all(|output| *output == outputs[0]), "inspect {operand}: {outputs:#?}");
}

// A small seeded generator (splitmix64), so the loop repeats exactly.
fn next(state: &mut u64) -> usize {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut value = *state;
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (value ^ (value >> 31)) as usize
}

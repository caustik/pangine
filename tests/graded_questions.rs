use pangine::{CompletionGrade, ConceptId, Pangine};

const THREE_X_MEMORY: [&str; 7] =
    ["([E]->[A])([B]->[F])", "([E]->[A])([B]->[D])", "([C]->[A])([B]->[F])", "([C]->[A])([B]->[D])", "[C]->[A]", "[B]->[G]", "[H]->[A]"];

#[test]
fn a_graded_question_composes_parts_seen_separately_and_interpolates_their_probabilities() {
    let mut pangine = Pangine::new();
    for experience in THREE_X_MEMORY {
        must_ref(&mut pangine, &format!("{{m}} ~= {experience}"));
    }

    // `@` keeps the pairs observed whole.
    must_ref(&mut pangine, "{m} @ ({p}->[A])([B]->{q})");
    assert_eq!(must_ref(&mut pangine, "$({p}->{q})"), must_ref(&mut pangine, "([C]->[D])([C]->[F])([E]->[D])([E]->[F])"));

    // `@~` adds the pairs composed from separate experiences. Interpolation
    // keeps the observed pairs ahead, as the 3.x Percept Hierarchy note asked.
    must_ref(&mut pangine, "{m} @~ ({x}->[A])([B]->{y})");
    assert_eq!(
        readings(&mut pangine, "{x}->{y}"),
        vec![
            ("[C]->[D]".to_owned(), 9.0 / 40.0),
            ("[C]->[F]".to_owned(), 9.0 / 40.0),
            ("[E]->[D]".to_owned(), 23.0 / 120.0),
            ("[E]->[F]".to_owned(), 23.0 / 120.0),
            ("[C]->[G]".to_owned(), 1.0 / 20.0),
            ("[E]->[G]".to_owned(), 1.0 / 30.0),
            ("[H]->[D]".to_owned(), 1.0 / 30.0),
            ("[H]->[F]".to_owned(), 1.0 / 30.0),
            ("[H]->[G]".to_owned(), 1.0 / 60.0),
        ]
    );
    // Reading one output adds the pairs that give each value, so it agrees
    // with reading both.
    assert_eq!(readings(&mut pangine, "{x}"), vec![("[C]".to_owned(), 1.0 / 2.0), ("[E]".to_owned(), 5.0 / 12.0), ("[H]".to_owned(), 1.0 / 12.0)]);

    // `$` shows the probabilities as shares of their common denominator.
    assert_eq!(
        must_ref(&mut pangine, "$({x}->{y})"),
        must_ref(&mut pangine, "x27([C]->[D])x27([C]->[F])x23([E]->[D])x23([E]->[F])x6([C]->[G])x4([E]->[G])x4([H]->[D])x4([H]->[F])x2([H]->[G])")
    );
    assert_eq!(must_ref(&mut pangine, "${x}"), must_ref(&mut pangine, "x6[C]x5[E][H]"));
    assert_eq!(must_ref(&mut pangine, "^({x}->{y})"), must_ref(&mut pangine, "[C]->[D]"));
}

#[test]
fn the_removed_induction_now_prefers_the_case_observed_whole_and_labels_the_composed_one() {
    let mut pangine = Pangine::new();
    for experience in ["[E]->[A]", "[E]->[A]", "[E]->[A]", "([C]->[A])([B]->[D])"] {
        must_ref(&mut pangine, &format!("{{memory}} ~= {experience}"));
    }

    must_ref(&mut pangine, "{memory} @ ({exact}->[A])([B]->[D])");
    assert_eq!(must_ref(&mut pangine, "${exact}"), must_ref(&mut pangine, "[C]"));

    must_ref(&mut pangine, "{memory} @~ ({x}->[A])([B]->[D])");
    assert_eq!(readings(&mut pangine, "{x}"), vec![("[C]".to_owned(), 5.0 / 8.0), ("[E]".to_owned(), 3.0 / 8.0)]);

    let x = pangine.reference_percept("x");
    let view = pangine.answer_view(&x).expect("graded answer");
    let possibilities = view.possibilities(&mut pangine).expect("inspectable answer");
    let grades = |possibility: &pangine::AnswerPossibility| possibility.support().iter().map(|support| support.grade()).collect::<Vec<_>>();
    assert!(grades(&possibilities[0]).contains(&CompletionGrade::Exact), "C was observed whole");
    assert!(grades(&possibilities[1]).iter().all(|grade| *grade == CompletionGrade::Composed), "E is only composed");
}

#[test]
fn similar_cases_enter_below_the_exact_and_composed_answers() {
    let mut pangine = Pangine::new();
    for experience in ["([E]->[A])([K]->[L])", "([E]->[A])([M]->[N])", "([E]->[A])([P]->[Q])", "([C]->[A])([B]->[D])"] {
        must_ref(&mut pangine, &format!("{{memory}} ~= {experience}"));
    }

    // Each partial experience also matches the question's shape with `[B]->[D]`
    // renamed, so E gains support at distance 2 below its composed support.
    must_ref(&mut pangine, "{memory} @~ ({x}->[A])([B]->[D])");
    assert_eq!(readings(&mut pangine, "{x}"), vec![("[C]".to_owned(), 17.0 / 28.0), ("[E]".to_owned(), 11.0 / 28.0)]);
    let grades = support_grades(&mut pangine, "{x}");
    assert_eq!(grades[0], vec![CompletionGrade::Exact]);
    assert!(grades[1].contains(&CompletionGrade::Composed) && grades[1].contains(&CompletionGrade::Generalized { distance: 2 }));
}

#[test]
fn a_remembered_case_answers_a_new_one_in_its_own_terms() {
    let mut pangine = Pangine::new();
    must_ref(&mut pangine, "{families} ~= ([Tom]->[parent-of]->[Bob])([Bob]->[parent-of]->[Ann])([Tom]->[grandparent-of]->[Ann])");
    must_ref(&mut pangine, "{families} ~= ([Liz]->[parent-of]->[Max])([Max]->[parent-of]->[Ivy])([Liz]->[grandparent-of]->[Ivy])");
    let question = "([Joe]->[parent-of]->[Sue])([Sue]->[parent-of]->[Kim])([Joe]->[grandparent-of]->{who})";

    assert_eq!(pangine.reference_concept(&format!("{{families}} @ {question}")).unwrap(), None);
    let completed = must_ref(&mut pangine, &format!("{{families}} @~ {question}"));
    assert_eq!(completed, must_ref(&mut pangine, "x2(([Joe]->[parent-of]->[Sue])([Sue]->[parent-of]->[Kim])([Joe]->[grandparent-of]->[Kim]))"));

    // Each family keeps its people in the question's positions at distance 5.
    // Splitting the question's repeated names would cost more, so no family
    // answers with its own grandchild.
    assert_eq!(readings(&mut pangine, "{who}"), vec![("[Kim]".to_owned(), 1.0)]);
    assert_eq!(support_grades(&mut pangine, "{who}"), vec![vec![CompletionGrade::Generalized { distance: 5 }, CompletionGrade::Generalized { distance: 5 }]]);
}

#[test]
fn a_nearby_board_shares_its_move_below_the_exact_game() {
    let mut pangine = Pangine::new();
    for game in ["[x]->[_]->[o]->[c2]", "[x]->[_]->[_]->[c3]", "[x]->[_]->[_]->[c3]"] {
        must_ref(&mut pangine, &format!("{{games}} ~= {game}"));
    }

    must_ref(&mut pangine, "{games} @~ [x]->[_]->[o]->{move}");
    assert_eq!(readings(&mut pangine, "{move}"), vec![("[c2]".to_owned(), 2.0 / 3.0), ("[c3]".to_owned(), 1.0 / 3.0)]);
    assert_eq!(support_grades(&mut pangine, "{move}"), vec![vec![CompletionGrade::Exact], vec![CompletionGrade::Generalized { distance: 1 }]]);
    assert_eq!(must_ref(&mut pangine, "${move}"), must_ref(&mut pangine, "x2[c2][c3]"));
}

#[test]
fn the_2x_xor_note_answers_by_analogy() {
    let mut pangine = Pangine::new();
    must_ref(&mut pangine, "{notes} ~= ((([0]->[pair])->[1])->[xor])->[0]");
    must_ref(&mut pangine, "{notes} @~ ((([1]->[pair])->[0])->[xor])->{answer}");
    assert_eq!(must_ref(&mut pangine, "${answer}"), must_ref(&mut pangine, "[1]"));
    assert_eq!(support_grades(&mut pangine, "{answer}"), vec![vec![CompletionGrade::Generalized { distance: 2 }]]);
}

#[test]
fn a_case_must_share_a_name_and_supply_each_part_from_its_own_part() {
    let mut pangine = Pangine::new();
    // Nothing in this memory shares a name with the question.
    must_ref(&mut pangine, "{memory} ~= [c]->[d]->[e]");
    assert_eq!(pangine.reference_concept("{memory} @~ [a]->[b]->{x}").unwrap(), None);

    // One remembered relationship cannot answer both parts of a question.
    must_ref(&mut pangine, "{closet} ~= [top]->[green]");
    assert_eq!(pangine.reference_concept("{closet} @~ ([top]->{shirt})([bottom]->{pants})").unwrap(), None);
}

#[test]
fn a_probability_reads_as_a_fraction_text_and_number() {
    let mut pangine = Pangine::new();
    for experience in THREE_X_MEMORY {
        must_ref(&mut pangine, &format!("{{m}} ~= {experience}"));
    }
    must_ref(&mut pangine, "{m} @~ ({x}->[A])([B]->{y})");
    let projection = must_ref(&mut pangine, "{x}->{y}");
    let view = pangine.answer_view(&projection).expect("linked answer");
    let possibilities = view.possibilities(&mut pangine).expect("inspectable answer");

    let first = possibilities[0].probability();
    assert_eq!(first.fraction(), Some((9, 40)));
    assert_eq!(first.to_string(), "9/40");
    assert!((first.as_f64() - 0.225).abs() < 1e-15);
    assert!(!first.is_zero());
    assert!(possibilities.windows(2).all(|pair| pair[0].probability() >= pair[1].probability()));
    assert_eq!(possibilities.last().map(|possibility| possibility.probability().to_string()), Some("1/60".to_owned()));
}

#[test]
fn a_graded_answer_with_many_levels_still_answers() {
    // One exact case and one case at each distance from 1 to 28. Exact shares
    // would need a 68-bit denominator, more than `$` can store as evidence
    // counts, so it shows millionths.
    let mut pangine = Pangine::new();
    let positions = (1..=29).map(|position| format!("[p{position}]")).collect::<Vec<_>>();
    for distance in 0..=28 {
        let cells = positions.iter().enumerate().map(|(index, name)| if index < distance { format!("[q{}]", index + 1) } else { name.clone() });
        must_ref(&mut pangine, &format!("{{memory}} ~= {}->[a{distance}]", cells.collect::<Vec<_>>().join("->")));
    }
    let question = format!("{{memory}} @~ {}->{{x}}", positions.join("->"));
    must_ref(&mut pangine, &question);

    let millionths = [693_147, 193_147, 68_147, 26_481, 10_856, 4_606, 2_001, 885, 397, 180, 82, 38, 18, 8, 4, 2, 1];
    let expected = millionths.iter().enumerate().map(|(index, share)| format!("x{share}[a{index}]")).collect::<String>();
    assert_eq!(must_ref(&mut pangine, "${x}"), must_ref(&mut pangine, &expected));
    let x = pangine.reference_percept("x");
    let view = pangine.answer_view(&x).expect("linked answer");
    let top = view.possibilities(&mut pangine).expect("inspectable answer")[0].probability();
    assert_eq!(top.to_string(), "0.693147");
    assert!(top.fraction().is_some(), "the exact fraction still fits in 128 bits");
    let readings = readings(&mut pangine, "{x}");
    assert_eq!(readings.len(), 29);
    assert_eq!(readings[0].0, "[a0]");
    assert!((readings[0].1 - 0.693_147_180_563_974_2).abs() < 1e-15);
    assert!(pangine.reference_concept("^~{x}").unwrap().is_some());

    must_ref(&mut pangine, &question);
    assert_eq!(must_ref(&mut pangine, "^{x}"), must_ref(&mut pangine, "[a0]"));
}

#[test]
fn an_adjustment_keeps_the_grade_of_the_evidence_it_imports() {
    let mut pangine = Pangine::new();
    must_ref(&mut pangine, "{options} ~= [hall]->[north]->[left]");
    must_ref(&mut pangine, "{options} ~= [hall]->[north]->[right]");
    must_ref(&mut pangine, "{trips} ~= [lobby]->[north]->[left]");
    must_ref(&mut pangine, "{options} @ [hall]->[north]->{way}");
    must_ref(&mut pangine, "{trips} @~ [hall]->[north]->{trip-way}");

    // The trip through the lobby supports left at distance 1, so it enters
    // below the hall's own options instead of counting as one of them.
    assert_eq!(must_ref(&mut pangine, "{way} @+= {trip-way}"), must_ref(&mut pangine, "x7[left]x5[right]"));
    assert_eq!(readings(&mut pangine, "{way}"), vec![("[left]".to_owned(), 7.0 / 12.0), ("[right]".to_owned(), 5.0 / 12.0)]);
    assert_eq!(
        support_grades(&mut pangine, "{way}"),
        vec![vec![CompletionGrade::Exact, CompletionGrade::Generalized { distance: 1 }], vec![CompletionGrade::Exact]]
    );

    // The imported grade crosses an engine boundary with the answer.
    let way = pangine.reference_percept("way");
    let value = pangine.linked_answer_value(&way).expect("adjusted answer value");
    let spelling = pangine.format_concept(&value, false);
    let mut restored = Pangine::new();
    let transported = must_ref(&mut restored, &spelling);
    assert!(restored.install_answer_value(&transported));
    assert_eq!(readings(&mut restored, "{way}"), readings(&mut pangine, "{way}"));
    assert_eq!(support_grades(&mut restored, "{way}"), support_grades(&mut pangine, "{way}"));

    // Exact counterevidence still applies at the exact level.
    must_ref(&mut pangine, "{dead-ends} ~= [hall]->[north]->[right]");
    must_ref(&mut pangine, "{dead-ends} @ [hall]->[north]->{dead-end}");
    must_ref(&mut pangine, "{way} @-= {dead-end}");
    assert_eq!(readings(&mut pangine, "{way}"), vec![("[left]".to_owned(), 1.0), ("[right]".to_owned(), 0.0)]);

    // A graded answer itself cannot be adjusted: each of one value's rows at
    // different grades would take the same evidence.
    assert!(pangine.reference_concept("{trip-way} @+= {way}").is_err());
}

#[test]
fn a_graded_question_with_only_exact_rows_answers_like_the_exact_question() {
    let mut pangine = Pangine::new();
    for (experience, repetitions) in [("[morning]->[birds]", 2), ("[morning]->[traffic]", 1)] {
        for _ in 0..repetitions {
            must_ref(&mut pangine, &format!("{{world}} ~= {experience}"));
        }
    }

    must_ref(&mut pangine, "{world} @ [morning]->{exact}");
    must_ref(&mut pangine, "{world} @~ [morning]->{graded}");
    assert_eq!(must_ref(&mut pangine, "${graded}"), must_ref(&mut pangine, "${exact}"));
    assert_eq!(readings(&mut pangine, "{graded}"), readings(&mut pangine, "{exact}"));
    assert_eq!(must_ref(&mut pangine, "^{graded}"), must_ref(&mut pangine, "[birds]"));
}

#[test]
fn a_graded_question_without_evidence_returns_nothing() {
    let mut pangine = Pangine::new();
    must_ref(&mut pangine, "{world} ~= [morning]->[birds]");
    assert_eq!(pangine.reference_concept("{world} @~ [evening]->{answer}").unwrap(), None);
    assert_eq!(pangine.reference_concept("${answer}").unwrap(), None);
}

#[test]
fn completions_report_their_grades() {
    let mut pangine = Pangine::new();
    for experience in THREE_X_MEMORY {
        must_ref(&mut pangine, &format!("{{m}} ~= {experience}"));
    }
    let memory = pangine.reference_percept("m");
    let question = must_ref(&mut pangine, "({x}->[A])([B]->{y})");

    let exact = pangine.complete(&memory, &question).expect("exact completion");
    assert_eq!(exact.completions().len(), 4);
    assert!(exact.completions().iter().all(|completion| completion.grade() == CompletionGrade::Exact));

    let graded = pangine.complete_graded(&memory, &question).expect("graded completion");
    let composed = graded.completions().iter().filter(|completion| completion.grade() == CompletionGrade::Composed).count();
    assert_eq!(graded.completions().len() - composed, 4, "the graded result keeps every exact row");
    assert!(composed > 0);
    assert!(graded
        .completions()
        .iter()
        .filter(|completion| completion.grade() == CompletionGrade::Composed)
        .all(|completion| completion.evidence().len() == 2));
}

#[test]
fn a_graded_answer_crosses_an_engine_boundary_with_its_grades() {
    let mut pangine = Pangine::new();
    for experience in THREE_X_MEMORY {
        must_ref(&mut pangine, &format!("{{m}} ~= {experience}"));
    }
    must_ref(&mut pangine, "{m} @~ ({x}->[A])([B]->{y})");
    must_ref(&mut pangine, "{families} ~= ([Tom]->[parent-of]->[Bob])([Bob]->[parent-of]->[Ann])([Tom]->[grandparent-of]->[Ann])");
    must_ref(&mut pangine, "{families} @~ ([Joe]->[parent-of]->[Sue])([Sue]->[parent-of]->[Kim])([Joe]->[grandparent-of]->{who})");
    let who = pangine.reference_percept("who");
    let generalized = pangine.linked_answer_value(&who).expect("generalized answer value");
    let generalized_spelling = pangine.format_concept(&generalized, false);
    let x = pangine.reference_percept("x");
    let value = pangine.linked_answer_value(&x).expect("graded answer value");
    let spelling = pangine.format_concept(&value, false);

    let mut restored = Pangine::new();
    let transported = must_ref(&mut restored, &spelling);
    assert!(restored.install_answer_value(&transported));
    let restored_pairs = must_ref(&mut restored, "$({x}->{y})");
    let original_pairs = must_ref(&mut pangine, "$({x}->{y})");
    assert_eq!(restored.format_concept(&restored_pairs, false), pangine.format_concept(&original_pairs, false));
    assert_eq!(readings(&mut restored, "{x}"), readings(&mut pangine, "{x}"));

    let transported = must_ref(&mut restored, &generalized_spelling);
    assert!(restored.install_answer_value(&transported));
    assert_eq!(support_grades(&mut restored, "{who}"), support_grades(&mut pangine, "{who}"));
    assert_eq!(must_ref(&mut restored, "${who}"), must_ref(&mut restored, "[Kim]"));
}

#[test]
fn reading_one_output_of_a_graded_answer_agrees_with_reading_them_all() {
    let mut pangine = Pangine::new();
    for experience in ["[here]->[role]->[a]->[one]", "[here]->[role]->[a]->[two]", "[there]->[role]->[b]->[one]", "[there]->[role]->[b]->[two]"] {
        must_ref(&mut pangine, &format!("{{m}} ~= {experience}"));
    }
    must_ref(&mut pangine, "{m} @~ [here]->[role]->{x}->{y}");
    assert_eq!(
        readings(&mut pangine, "{x}->{y}"),
        vec![
            ("[a]->[one]".to_owned(), 3.0 / 8.0),
            ("[a]->[two]".to_owned(), 3.0 / 8.0),
            ("[b]->[one]".to_owned(), 1.0 / 8.0),
            ("[b]->[two]".to_owned(), 1.0 / 8.0),
        ]
    );

    // Interpolating `{x}` on its own would give `[a]` 5/6, because the exact
    // level holds one value of `{x}` but two pairs. Each value instead adds
    // the pairs that give it.
    assert_eq!(readings(&mut pangine, "{x}"), vec![("[a]".to_owned(), 3.0 / 4.0), ("[b]".to_owned(), 1.0 / 4.0)]);
    assert_eq!(readings(&mut pangine, "{y}"), vec![("[one]".to_owned(), 1.0 / 2.0), ("[two]".to_owned(), 1.0 / 2.0)]);
    assert_eq!(must_ref(&mut pangine, "${x}"), must_ref(&mut pangine, "x3[a][b]"));

    // A choice keeps the compatible rows, and the remaining rows are read again.
    assert_eq!(must_ref(&mut pangine, "^{x}"), must_ref(&mut pangine, "[a]"));
    assert_eq!(readings(&mut pangine, "{x}->{y}"), vec![("[a]->[one]".to_owned(), 1.0 / 2.0), ("[a]->[two]".to_owned(), 1.0 / 2.0)]);
}

#[test]
fn every_view_of_a_graded_answer_reads_one_distribution() {
    let mut state = 0x0D15_7B17_u64;
    let mut mixed_grades = 0;
    for _ in 0..64 {
        let mut pangine = Pangine::new();
        for _ in 0..3 + next(&mut state) % 6 {
            let place = ["here", "there"][next(&mut state) % 2];
            let relation = ["role", "kind"][next(&mut state) % 2];
            let (x, y) = (["a", "b", "c"][next(&mut state) % 3], ["one", "two", "three"][next(&mut state) % 3]);
            must_ref(&mut pangine, &format!("{{m}} ~= [{place}]->[{relation}]->[{x}]->[{y}]"));
        }
        for _ in 0..next(&mut state) % 5 {
            let (x, y) = (["a", "b", "c"][next(&mut state) % 3], ["one", "two", "three"][next(&mut state) % 3]);
            let experience = match next(&mut state) % 3 {
                0 => format!("([top]->[{x}])([bottom]->[{y}])"),
                1 => format!("[top]->[{x}]"),
                _ => format!("[bottom]->[{y}]"),
            };
            must_ref(&mut pangine, &format!("{{m}} ~= {experience}"));
        }

        for question in ["{m} @~ [here]->[role]->{x}->{y}", "{m} @~ ([top]->{x})([bottom]->{y})"] {
            if pangine.reference_concept(question).expect("a valid question").is_none() {
                continue;
            }
            let grades = support_grades(&mut pangine, "{x}->{y}").concat();
            if grades.contains(&CompletionGrade::Exact) && grades.iter().any(|grade| *grade != CompletionGrade::Exact) {
                mixed_grades += 1;
            }

            // Every output's reading adds the pairs that give each of its values.
            let pairs = fractions(&mut pangine, "{x}->{y}");
            assert_eq!(pairs.values().fold((0, 1), |total, fraction| add(total, *fraction)), (1, 1), "{question}: {pairs:?}");
            for (output, side) in [("{x}", 0), ("{y}", 1)] {
                let mut marginal = std::collections::BTreeMap::new();
                for (pair, fraction) in &pairs {
                    let (x, y) = pair.split_once("->").expect("a pair");
                    let value = [x, y][side].to_owned();
                    let total = marginal.entry(value).or_insert((0, 1));
                    *total = add(*total, *fraction);
                }
                assert_eq!(fractions(&mut pangine, output), marginal, "{question} read through {output}");
            }
        }
    }
    assert!(mixed_grades >= 16, "the generated answers must mix exact rows with composed or generalized ones: {mixed_grades}");
}

#[test]
fn structured_generalized_answers_map_unambiguous_names_into_question_terms() {
    let mut pangine = Pangine::new();
    must_ref(&mut pangine, "{families} ~= ([Tom]->[parent-of]->[Bob])([Bob]->[parent-of]->[Ann])([Tom]->[plan]->([Bob]->[guides]->[Ann]))");
    must_ref(&mut pangine, "{families} @~ ([Joe]->[parent-of]->[Sue])([Sue]->[parent-of]->[Kim])([Joe]->[plan]->{step})");
    assert_eq!(must_ref(&mut pangine, "${step}"), must_ref(&mut pangine, "[Sue]->[guides]->[Kim]"));

    // Unordered compound answers also map aligned names while keeping
    // unaligned labels intact.
    must_ref(&mut pangine, "{groups} ~= ([Tom]->[parent-of]->[Bob])([Bob]->[parent-of]->[Ann])([Tom]->[roles]->(([Bob]->[mentor])([Ann]->[student])))");
    must_ref(&mut pangine, "{groups} @~ ([Joe]->[parent-of]->[Sue])([Sue]->[parent-of]->[Kim])([Joe]->[roles]->{roles})");
    assert_eq!(must_ref(&mut pangine, "${roles}"), must_ref(&mut pangine, "([Sue]->[mentor])([Kim]->[student])"));

    // When two distinct question names align to the same case name, that
    // reverse mapping is ambiguous and stays literal while unambiguous names
    // still map back.
    must_ref(&mut pangine, "{ambiguous} ~= ([X]->[rel]->[X])([X]->[tag]->([X]->[Y]))");
    must_ref(&mut pangine, "{ambiguous} @~ ([A]->[rel]->[B])([A]->[tag]->{pair})");
    assert_eq!(must_ref(&mut pangine, "${pair}"), must_ref(&mut pangine, "[X]->[Y]"));
}

#[test]
fn large_multi_clause_graphs_generalize_without_combinatorial_blowup() {
    // 38-relationship circuit-shaped graphs: the shape that caused an OOM under
    // 1.0.0's eager Cartesian join now solves cleanly with branch-and-bound.
    fn circuit_graph(prefix: &str, role: Option<&str>) -> String {
        let mut clauses = Vec::new();
        for node in 0..16 {
            let kind = if node % 3 == 0 { "attn" } else { "mlp" };
            clauses.push(format!("([{prefix}-n{node}]->[kind]->[{kind}])"));
        }
        for node in 0..15 {
            clauses.push(format!("([{prefix}-n{node}]->[edge]->[{prefix}-n{}])", node + 1));
        }
        for step in 0..6 {
            clauses.push(format!("([{prefix}-n{}]->[skip]->[{prefix}-n{}])", step * 2, step * 2 + 3));
        }
        match role {
            Some(role) => clauses.push(format!("([{prefix}-n15]->[role]->[{role}])")),
            None => clauses.push(format!("([{prefix}-n15]->[role]->{{role}})")),
        }
        assert_eq!(clauses.len(), 38);
        clauses.concat()
    }

    let mut pangine = Pangine::new();
    for index in 0..10 {
        let role = if index < 7 { "aggregator" } else { "router" };
        let experience = circuit_graph(&format!("c{index}"), Some(role));
        must_ref(&mut pangine, &format!("{{circuits}} ~= {experience}"));
    }

    let memory = pangine.reference_percept("circuits");
    let question = must_ref(&mut pangine, &circuit_graph("query", None));
    let result = pangine.complete_graded(&memory, &question).expect("graded circuit completion");
    assert!(!result.generalization_budget_exceeded(), "38-clause circuit alignment should finish within default budget");
    assert_eq!(result.completions().len(), 10);

    must_ref(&mut pangine, &format!("{{circuits}} @~ {}", circuit_graph("query", None)));
    assert_eq!(readings(&mut pangine, "{role}"), vec![("[aggregator]".to_owned(), 0.7), ("[router]".to_owned(), 0.3)]);
    assert_eq!(must_ref(&mut pangine, "^{role}"), must_ref(&mut pangine, "[aggregator]"));
}

#[test]
fn generalization_step_budget_skips_exceeded_experiences_identically_across_partitions() {
    let mut single = Pangine::new();
    let mut divided = Pangine::new();
    assert!(divided.set_partitions(3));

    // A symmetric multi-clause case where exploring all alignments needs more
    // than 2 steps, alongside an unrelated case that finishes immediately.
    let symmetric = "([t1]->[e]->[t2])([t2]->[e]->[t3])([t3]->[e]->[t4])([t4]->[e]->[t1])([t1]->[out]->[good])";
    let simple = "([q1]->[only]->[ok])";
    for engine in [&mut single, &mut divided] {
        must_ref(engine, &format!("{{m}} ~= {symmetric}"));
        must_ref(engine, &format!("{{m}} ~= {simple}"));
        engine.set_generalization_step_budget(2);
    }

    let question_text = "([a1]->[e]->[a2])([a2]->[e]->[a3])([a3]->[e]->[a4])([a4]->[e]->[a1])([a1]->[out]->{ans})";
    let single_mem = single.reference_percept("m");
    let single_q = must_ref(&mut single, question_text);
    let single_res = single.complete_graded(&single_mem, &single_q).expect("bounded single result");

    let divided_mem = divided.reference_percept("m");
    let divided_q = must_ref(&mut divided, question_text);
    let divided_res = divided.complete_graded(&divided_mem, &divided_q).expect("bounded divided result");

    assert!(single_res.generalization_budget_exceeded());
    assert!(divided_res.generalization_budget_exceeded());
    assert!(single_res.completions().is_empty(), "skipped experiences must not emit unproven distances");
    assert!(divided_res.completions().is_empty());
    let skipped_single = single_res.skipped_generalizations().iter().map(|c| single.format_concept(c, false)).collect::<Vec<_>>();
    let skipped_divided = divided_res.skipped_generalizations().iter().map(|c| divided.format_concept(c, false)).collect::<Vec<_>>();
    assert_eq!(skipped_single, skipped_divided);
    assert_eq!(skipped_single.len(), 1);

    // Raising the budget completes the alignment identically in both engines.
    for engine in [&mut single, &mut divided] {
        engine.set_generalization_step_budget(Pangine::DEFAULT_GENERALIZATION_STEP_BUDGET);
    }
    let single_full = single.complete_graded(&single_mem, &single_q).expect("full single result");
    let divided_full = divided.complete_graded(&divided_mem, &divided_q).expect("full divided result");
    assert!(!single_full.generalization_budget_exceeded());
    assert!(!divided_full.generalization_budget_exceeded());
    assert_eq!(single_full.completions().len(), divided_full.completions().len());
    assert!(!single_full.completions().is_empty());
}

#[test]
fn generalized_answers_expose_name_alignments_through_api_transport_and_adjustments() {
    let mut pangine = Pangine::new();
    must_ref(&mut pangine, "{families} ~= ([Tom]->[parent-of]->[Bob])([Bob]->[parent-of]->[Ann])([Tom]->[grandparent-of]->[Ann])");
    let question_text = "([Joe]->[parent-of]->[Sue])([Sue]->[parent-of]->[Kim])([Joe]->[grandparent-of]->{who})";
    let families = pangine.reference_percept("families");
    let question = must_ref(&mut pangine, question_text);

    let result = pangine.complete_graded(&families, &question).expect("graded completion");
    assert_eq!(result.completions().len(), 1);
    let mut row_pairs = result.completions()[0]
        .alignments()
        .iter()
        .map(|a| (pangine.format_concept(a.question(), false), pangine.format_concept(a.case_value(), false)))
        .collect::<Vec<_>>();
    row_pairs.sort();
    assert_eq!(row_pairs, vec![("[Joe]".to_owned(), "[Tom]".to_owned()), ("[Kim]".to_owned(), "[Ann]".to_owned()), ("[Sue]".to_owned(), "[Bob]".to_owned())]);

    // Alignments survive Answer inspection and cross-engine transport.
    must_ref(&mut pangine, &format!("{{families}} @~ {question_text}"));
    let who = pangine.reference_percept("who");
    let live_value = pangine.linked_answer_value(&who).expect("linked answer");
    let spelling = pangine.format_concept(&live_value, false);

    let mut restored = Pangine::new();
    let transported = must_ref(&mut restored, &spelling);
    assert!(restored.install_answer_value(&transported));
    let restored_who = restored.reference_percept("who");
    let view = restored.answer_view(&restored_who).expect("restored view");
    let possibilities = view.possibilities(&mut restored).expect("restored possibilities");
    let mut support_pairs = possibilities[0].support()[0]
        .alignments()
        .iter()
        .map(|a| (restored.format_concept(a.question(), false), restored.format_concept(a.case_value(), false)))
        .collect::<Vec<_>>();
    support_pairs.sort();
    assert_eq!(support_pairs, row_pairs);

    // Split alignments report every distinct case value a repeated question
    // name mapped onto.
    must_ref(&mut pangine, "{split} ~= ([X]->[rel]->[Y])([Z]->[tag]->[ok])");
    must_ref(&mut pangine, "{split} @~ ([A]->[rel]->[B])([A]->[tag]->{val})");
    let val = pangine.reference_percept("val");
    let split_view = pangine.answer_view(&val).expect("split view");
    let split_poss = split_view.possibilities(&mut pangine).expect("split possibilities");
    let mut split_pairs = split_poss[0].support()[0]
        .alignments()
        .iter()
        .map(|a| (pangine.format_concept(a.question(), false), pangine.format_concept(a.case_value(), false)))
        .collect::<Vec<_>>();
    split_pairs.sort();
    assert_eq!(split_pairs, vec![("[A]".to_owned(), "[X]".to_owned()), ("[A]".to_owned(), "[Z]".to_owned()), ("[B]".to_owned(), "[Y]".to_owned())]);
}

#[test]
fn entity_bijection_transfers_multi_hop_relations_at_distance_zero() {
    let mut pangine = Pangine::new();
    must_ref(
        &mut pangine,
        "{family} ~= (<Alice>->[parent]-><Bob>)(<Bob>->[parent]-><Carol>)(<Alice>->[grandparent]-><Carol>)(<Alice>->[summary]->(<Carol>->[generation]->[third]))",
    );
    must_ref(
        &mut pangine,
        "{family} ~= (<Dave>->[parent]-><Eve>)(<Eve>->[parent]-><Frank>)(<Dave>->[grandparent]-><Frank>)(<Dave>->[summary]->(<Frank>->[generation]->[third]))",
    );

    // Unseen family <Tom>, <Joe>, <Max> matches both remembered families at distance 0
    // and respecializes both atomic and structured entity outputs back to <Max>.
    must_ref(&mut pangine, "{family} @~ (<Tom>->[parent]-><Joe>)(<Joe>->[parent]-><Max>)(<Tom>->[grandparent]->{who})(<Tom>->[summary]->{summary})");
    assert_eq!(must_ref(&mut pangine, "^{who}"), must_ref(&mut pangine, "<Max>"));
    assert_eq!(must_ref(&mut pangine, "^{summary}"), must_ref(&mut pangine, "<Max>->[generation]->[third]"));
    assert_eq!(support_grades(&mut pangine, "{who}"), vec![vec![CompletionGrade::Generalized { distance: 0 }, CompletionGrade::Generalized { distance: 0 }]]);

    let who = must_ref(&mut pangine, "{who}");
    let view = pangine.answer_view(&who).expect("linked entity answer");
    let possibilities = view.possibilities(&mut pangine).expect("inspectable entity answer");
    assert_eq!(possibilities.len(), 1);
    let mut all_alignments = possibilities[0]
        .support()
        .iter()
        .map(|support| {
            let mut pairs = support
                .alignments()
                .iter()
                .map(|alignment| (pangine.format_concept(alignment.question(), false), pangine.format_concept(alignment.case_value(), false)))
                .collect::<Vec<_>>();
            pairs.sort();
            pairs
        })
        .collect::<Vec<_>>();
    all_alignments.sort();
    assert_eq!(
        all_alignments,
        vec![
            vec![("<Joe>".to_owned(), "<Bob>".to_owned()), ("<Max>".to_owned(), "<Carol>".to_owned()), ("<Tom>".to_owned(), "<Alice>".to_owned())],
            vec![("<Joe>".to_owned(), "<Eve>".to_owned()), ("<Max>".to_owned(), "<Frank>".to_owned()), ("<Tom>".to_owned(), "<Dave>".to_owned())],
        ]
    );

    // Asking about a remembered family literally produces Exact from its own
    // experience (no generalized duplicate) and distance-0 from the other family.
    must_ref(&mut pangine, "{family} @~ (<Alice>->[parent]-><Bob>)(<Bob>->[parent]-><Carol>)(<Alice>->[grandparent]->{exact_or_iso})");
    assert_eq!(must_ref(&mut pangine, "^{exact_or_iso}"), must_ref(&mut pangine, "<Carol>"));
    assert_eq!(support_grades(&mut pangine, "{exact_or_iso}"), vec![vec![CompletionGrade::Exact, CompletionGrade::Generalized { distance: 0 }]]);
}

#[test]
fn entity_bijection_rejects_splits_merges_and_vocabulary_crossings() {
    let mut pangine = Pangine::new();
    // Closed triangle: e1 appears at both ends of the chain.
    must_ref(&mut pangine, "{graph} ~= (<a1>->[r1]-><a2>)(<a2>->[r2]-><a3>)(<a1>->[r3]-><a3>)(<a1>->[label]->[closed])");
    // Open path: b4 is distinct from b1.
    must_ref(&mut pangine, "{graph} ~= (<b1>->[r1]-><b2>)(<b2>->[r2]-><b3>)(<b4>->[r3]-><b3>)(<b1>->[label]->[open])");
    // Vocabulary-only version with the same tokens must not cross into entity slots.
    must_ref(&mut pangine, "{graph} ~= ([c1]->[r1]->[c2])([c2]->[r2]->[c3])([c1]->[r3]->[c3])([c1]->[label]->[vocab-only])");

    // Closed query matches closed triangle completely (distance 0), rejects
    // splitting <q1> onto <b1>+<b4> (open path only partially matches 2 of 3
    // edges), and rejects vocabulary-only cases completely.
    must_ref(&mut pangine, "{graph} @~ (<q1>->[r1]-><q2>)(<q2>->[r2]-><q3>)(<q1>->[r3]-><q3>)(<q1>->[label]->{closed_out})");
    assert_eq!(readings(&mut pangine, "{closed_out}"), vec![("[closed]".to_owned(), 0.75), ("[open]".to_owned(), 0.25)]);
    assert_eq!(
        support_grades(&mut pangine, "{closed_out}"),
        vec![vec![CompletionGrade::Generalized { distance: 0 }], vec![CompletionGrade::ConcretePartial { unmatched_rels: 1, unmatched_clauses: 1 }]]
    );

    // Open query matches open path completely (distance 0), rejects merging
    // <q1> and <q4> onto <a1> (closed triangle only partially matches 2 of 3
    // edges), and rejects vocabulary-only cases completely.
    must_ref(&mut pangine, "{graph} @~ (<q1>->[r1]-><q2>)(<q2>->[r2]-><q3>)(<q4>->[r3]-><q3>)(<q1>->[label]->{open_out})");
    assert_eq!(readings(&mut pangine, "{open_out}"), vec![("[open]".to_owned(), 0.75), ("[closed]".to_owned(), 0.25)]);
    assert_eq!(
        support_grades(&mut pangine, "{open_out}"),
        vec![vec![CompletionGrade::Generalized { distance: 0 }], vec![CompletionGrade::ConcretePartial { unmatched_rels: 1, unmatched_clauses: 1 }]]
    );

    // Vocabulary query rejects both entity cases (Named cannot bind to Entity).
    must_ref(&mut pangine, "{graph} @~ ([v1]->[r1]->[v2])([v2]->[r2]->[v3])([v1]->[r3]->[v3])([v1]->[label]->{vocab_out})");
    assert_eq!(readings(&mut pangine, "{vocab_out}"), vec![("[vocab-only]".to_owned(), 1.0)]);
}

#[test]
fn partial_matching_ignores_distractors_and_prefers_connected_relational_core() {
    let mut pangine = Pangine::new();
    // Remember clean 3-cycle vs 2-chain examples without distractors.
    for i in 0..3 {
        must_ref(
            &mut pangine,
            &format!("{{graphs}} ~= (<a{i}_0>->[edge]-><a{i}_1>)(<a{i}_1>->[edge]-><a{i}_2>)(<a{i}_2>->[edge]-><a{i}_0>)(<a{i}_0>->[role]->[loop])"),
        );
        must_ref(&mut pangine, &format!("{{graphs}} ~= (<b{i}_0>->[edge]-><b{i}_1>)(<b{i}_1>->[edge]-><b{i}_2>)(<b{i}_0>->[role]->[chain])"));
    }

    // Query carries extra distractor attributes and an unrelated disconnected edge.
    must_ref(
        &mut pangine,
        "{graphs} @~ (<q0>->[edge]-><q1>)(<q1>->[edge]-><q2>)(<q2>->[edge]-><q0>)(<q1>->[noise]->[extra])(<d0>->[aux]-><d1>)(<q0>->[role]->{out})",
    );
    let dist = readings(&mut pangine, "{out}");
    assert_eq!(dist[0].0, "[loop]");
    assert!(dist[0].1 > 0.75, "3-cycle should dominate despite distractors: {dist:?}");
    let grades = support_grades(&mut pangine, "{out}");
    assert_eq!(
        grades[0],
        vec![
            CompletionGrade::ConcretePartial { unmatched_rels: 1, unmatched_clauses: 2 },
            CompletionGrade::ConcretePartial { unmatched_rels: 1, unmatched_clauses: 2 },
            CompletionGrade::ConcretePartial { unmatched_rels: 1, unmatched_clauses: 2 },
        ]
    );
}

#[test]
fn consolidate_induces_level1_schemas_drops_noise_and_recovers_coincidental_attributes() {
    let mut pangine = Pangine::new();
    for i in 0..4 {
        // Class A: 3-cycle where all 4 cases coincidentally share `n1 -> [kind] -> [mlp]`,
        // plus varying noise on `n0 -> [tag]`.
        let tag = if i % 2 == 0 { "[t0]" } else { "[t1]" };
        must_ref(
            &mut pangine,
            &format!(
                "{{m}} ~= (<a{i}_0>->[edge]-><a{i}_1>)(<a{i}_1>->[edge]-><a{i}_2>)(<a{i}_2>->[edge]-><a{i}_0>)(<a{i}_1>->[kind]->[mlp])(<a{i}_0>->[tag]->{tag})(<a{i}_0>->[role]->[loop])"
            ),
        );
        // Class B: 2-edge chain with mixed `n1 -> [kind]`.
        let kind = if i % 2 == 0 { "[attn]" } else { "[mlp]" };
        must_ref(
            &mut pangine,
            &format!("{{m}} ~= (<b{i}_0>->[edge]-><b{i}_1>)(<b{i}_1>->[edge]-><b{i}_2>)(<b{i}_1>->[kind]->{kind})(<b{i}_0>->[role]->[chain])"),
        );
    }

    let mem = pangine.reference_percept("m");
    let summary = pangine.consolidate(&mem).expect("mutable memory consolidates");
    assert!(summary.level1_schemas() >= 1, "expected induced L1 schemas: {summary:?}");
    assert_eq!(summary.concrete_experiences(), 8);
    let schemas = pangine.schemas(&mem);
    assert!(!schemas.is_empty());
    assert!(schemas.iter().all(|schema| pangine.format_concept(schema.concept(), false).contains("<?e0>")));

    // Query: 3-cycle with flipped coincidental attribute `kind = [attn]`.
    // M6 keeps the 3-cycle relational skeleton intact and degrades gracefully on the attribute.
    must_ref(&mut pangine, "{m} @~ (<q0>->[edge]-><q1>)(<q1>->[edge]-><q2>)(<q2>->[edge]-><q0>)(<q1>->[kind]->[attn])(<q0>->[role]->{out})");
    let dist = readings(&mut pangine, "{out}");
    assert_eq!(dist[0].0, "[loop]");
    assert!(dist[0].1 > 0.7, "M6 should recover the 3-cycle schema despite flipped attribute: {dist:?}");

    // Verify schema provenance and exact per-experience deduplication (8 total experiences across all possibilities).
    let out = must_ref(&mut pangine, "{out}");
    let view = pangine.answer_view(&out).expect("linked schema answer");
    let possibilities = view.possibilities(&mut pangine).expect("inspectable schema answer");
    let total_dedup_strength: i64 = possibilities.iter().map(|p| p.strength().count()).sum();
    assert_eq!(total_dedup_strength, 8, "every concrete experience must be counted exactly once");
    assert!(possibilities[0].support().iter().any(|s| s.schema().is_some() && matches!(s.grade(), CompletionGrade::SchemaL1 { .. })));

    // Adding a new experience invalidates stale schemas cleanly.
    must_ref(&mut pangine, "{m} ~= (<x0>->[edge]-><x1>)(<x0>->[role]->[chain])");
    assert!(pangine.schemas(&mem).is_empty(), "mutating memory clears stale derived schemas");
}

#[test]
fn consolidate_induces_level2_schemas_for_unseen_relation_transfer() {
    let mut pangine = Pangine::new();
    for (d_idx, (prim, sec)) in [("pipe", "bypass"), ("flow", "leap")].into_iter().enumerate() {
        for i in 0..4 {
            must_ref(
                &mut pangine,
                &format!(
                    "{{m}} ~= (<a{d_idx}_{i}_0>->[{prim}]-><a{d_idx}_{i}_1>)(<a{d_idx}_{i}_1>->[{prim}]-><a{d_idx}_{i}_2>)(<a{d_idx}_{i}_2>->[{prim}]-><a{d_idx}_{i}_0>)(<a{d_idx}_{i}_0>->[role]->[loop])"
                ),
            );
            must_ref(
                &mut pangine,
                &format!(
                    "{{m}} ~= (<b{d_idx}_{i}_0>->[{prim}]-><b{d_idx}_{i}_1>)(<b{d_idx}_{i}_1>->[{sec}]-><b{d_idx}_{i}_2>)(<b{d_idx}_{i}_0>->[role]->[chain])"
                ),
            );
        }
    }

    let mem = pangine.reference_percept("m");
    let summary = pangine.consolidate(&mem).expect("consolidate multi-domain memory");
    assert!(summary.level1_schemas() >= 2, "expected L1 schemas per domain: {summary:?}");
    assert!(summary.level2_schemas() >= 1, "expected L2 cross-domain schemas: {summary:?}");
    assert!(
        pangine.schemas(&mem).iter().any(|s| s.tier() == pangine::SchemaTier::Level2 && pangine.format_concept(s.concept(), false).contains("[?r0]")),
        "expected an inspectable Level-2 schema with relation variables"
    );

    // Query in completely unseen Domain C (`[wire]` / `[jump]`).
    must_ref(&mut pangine, "{m} @~ (<c0>->[wire]-><c1>)(<c1>->[wire]-><c2>)(<c2>->[wire]-><c0>)(<c0>->[role]->{loop_out})");
    let loop_dist = readings(&mut pangine, "{loop_out}");
    assert_eq!(loop_dist[0].0, "[loop]");
    assert!(loop_dist[0].1 > 0.8, "expected unseen-relation loop transfer: {loop_dist:?}");
    let loop_out = must_ref(&mut pangine, "{loop_out}");
    let loop_poss = pangine.answer_view(&loop_out).unwrap().possibilities(&mut pangine).unwrap();
    assert!(loop_poss[0].support().iter().any(|s| {
        matches!(s.grade(), CompletionGrade::SchemaL2 { .. })
            && s.alignments()
                .iter()
                .any(|a| pangine.format_concept(a.question(), false) == "[wire]" && pangine.format_concept(a.case_value(), false) == "[?r0]")
    }));

    must_ref(&mut pangine, "{m} @~ (<c0>->[wire]-><c1>)(<c1>->[jump]-><c2>)(<c0>->[role]->{chain_out})");
    let chain_dist = readings(&mut pangine, "{chain_out}");
    assert_eq!(chain_dist[0].0, "[chain]");
    assert!(chain_dist[0].1 > 0.8, "expected unseen-relation chain transfer: {chain_dist:?}");
}

#[test]
fn consolidate_retains_bic_verified_exception_entity_schema() {
    let mut pangine = Pangine::new();
    // Normal contexts: `[push]` usually wins, `[pull]` usually loses.
    for i in 0..5 {
        for _ in 0..4 {
            must_ref(&mut pangine, &format!("{{m}} ~= (<ctx_{i}>->[action]->[push])(<ctx_{i}>->[outcome]->[win])"));
            must_ref(&mut pangine, &format!("{{m}} ~= (<ctx_{i}>->[action]->[pull])(<ctx_{i}>->[outcome]->[lose])"));
        }
        must_ref(&mut pangine, &format!("{{m}} ~= (<ctx_{i}>->[action]->[push])(<ctx_{i}>->[outcome]->[lose])"));
    }
    // Exception context `<exc_0>`: `[push]` almost always loses.
    for _ in 0..16 {
        must_ref(&mut pangine, "{m} ~= (<exc_0>->[action]->[push])(<exc_0>->[outcome]->[lose])");
    }
    must_ref(&mut pangine, "{m} ~= (<exc_0>->[action]->[push])(<exc_0>->[outcome]->[win])");

    let mem = pangine.reference_percept("m");
    let summary = pangine.consolidate(&mem).expect("consolidate exception memory");
    assert!(summary.level1_schemas() >= 2, "expected general schemas plus concrete <exc_0> exception: {summary:?}");
    assert!(
        pangine.schemas(&mem).iter().any(|s| pangine.format_concept(s.concept(), false).contains("<exc_0>")),
        "expected BIC-verified concrete <exc_0> exception schema"
    );

    // Querying `<exc_0>` hits the finer concrete-entity schema (plus exact) and predicts `[lose]`.
    must_ref(&mut pangine, "{m} @~ (<exc_0>->[action]->[push])(<exc_0>->[outcome]->{exc_out})");
    let exc_dist = readings(&mut pangine, "{exc_out}");
    assert_eq!(exc_dist[0].0, "[lose]");
    assert!(exc_dist[0].1 > 0.75, "exception context should strongly prefer [lose]: {exc_dist:?}");
}

#[test]
fn consolidate_induces_entity_output_schema_for_grandparent() {
    let mut pangine = Pangine::new();
    must_ref(&mut pangine, "{family} ~= (<Alice>->[parent]-><Bob>)(<Bob>->[parent]-><Carol>)(<Alice>->[grandparent]-><Carol>)");
    must_ref(&mut pangine, "{family} ~= (<Dave>->[parent]-><Eve>)(<Eve>->[parent]-><Frank>)(<Dave>->[grandparent]-><Frank>)");
    must_ref(&mut pangine, "{family} ~= (<Gina>->[parent]-><Hank>)(<Hank>->[parent]-><Iris>)(<Gina>->[grandparent]-><Iris>)");

    let family = pangine.reference_percept("family");
    let summary = pangine.consolidate(&family).expect("consolidate family");
    assert_eq!(summary.level1_schemas(), 1);
    let schema_text = pangine.format_concept(pangine.schemas(&family)[0].concept(), false);
    assert!(schema_text.contains("[grandparent]"), "expected grandparent schema: {schema_text}");

    must_ref(&mut pangine, "{family} @~ (<Tom>->[parent]-><Joe>)(<Joe>->[parent]-><Max>)(<Tom>->[grandparent]->{who})");
    assert_eq!(must_ref(&mut pangine, "^{who}"), must_ref(&mut pangine, "<Max>"));
    assert!(support_grades(&mut pangine, "{who}")[0].iter().all(|grade| matches!(grade, CompletionGrade::SchemaL1 { .. })));
}

#[test]
fn consolidate_preserves_concrete_source_alignments_for_r2_continuation() {
    let mut pangine = Pangine::new();
    // 5 normal repos: [clean-cache] 4x each, [pin-legacy-sdk] 1x each.
    for i in 0..5 {
        for _ in 0..4 {
            must_ref(
                &mut pangine,
                &format!("{{m}} ~= (<ep_n_{i}>->[in-repo]-><repo_{i}>)(<ep_n_{i}>->[error]->[link-fail])(<ep_n_{i}>->[fix]->[clean-cache])"),
            );
        }
        must_ref(&mut pangine, &format!("{{m}} ~= (<ep_n_{i}>->[in-repo]-><repo_{i}>)(<ep_n_{i}>->[error]->[link-fail])(<ep_n_{i}>->[fix]->[pin-legacy-sdk])"));
    }
    // 1 noisy legacy repo: [pin-legacy-sdk] 25x, plus 2 unrelated episodes so BIC retains the [link-fail] schema.
    for _ in 0..25 {
        must_ref(&mut pangine, "{m} ~= (<ep_leg>->[in-repo]-><legacy-vst>)(<ep_leg>->[error]->[link-fail])(<ep_leg>->[fix]->[pin-legacy-sdk])");
    }
    for i in 0..3 {
        must_ref(&mut pangine, &format!("{{m}} ~= (<ep_o_{i}>->[in-repo]-><other_{i}>)(<ep_o_{i}>->[error]->[eperm])(<ep_o_{i}>->[fix]->[retry])"));
    }

    let mem = pangine.reference_percept("m");
    let summary = pangine.consolidate(&mem).expect("consolidate skewed memory");
    assert!(summary.level1_schemas() >= 2, "expected consolidated L1 schemas: {summary:?}");

    // Query fresh unseen repo: SchemaL1 matches, and per-source concrete entity alignments let R2
    // give each distinct repo equal continuation weight so [clean-cache] beats [pin-legacy-sdk].
    must_ref(&mut pangine, "{m} @~ (<ep_q>->[in-repo]-><fresh-app>)(<ep_q>->[error]->[link-fail])(<ep_q>->[fix]->{fix})");
    let fix_p = must_ref(&mut pangine, "{fix}");
    let fresh_repo = pangine.reference_entity("fresh-app");
    let fresh_view = pangine.answer_view(&fix_p).expect("linked answer");
    assert!(
        fresh_view.possibilities(&mut pangine).unwrap().iter().any(|p| p.support().iter().any(|s| matches!(s.grade(), CompletionGrade::SchemaL1 { .. }))),
        "expected SchemaL1 to fire after consolidate"
    );
    let fresh_r2 = fresh_view.continuation_probabilities(&mut pangine, &fresh_repo).expect("R2 continuation");
    let clean_id = pangine.reference_name("clean-cache");
    let legacy_id = pangine.reference_name("pin-legacy-sdk");
    assert!(
        fresh_r2[&clean_id].as_f64() > fresh_r2[&legacy_id].as_f64(),
        "R2 after consolidate must prefer [clean-cache] on a fresh repo: clean={} legacy={}",
        fresh_r2[&clean_id],
        fresh_r2[&legacy_id]
    );

    // Query `<legacy-vst>` itself: literal entity match stays in the finer same-context tier.
    must_ref(&mut pangine, "{m} @~ (<ep_q2>->[in-repo]-><legacy-vst>)(<ep_q2>->[error]->[link-fail])(<ep_q2>->[fix]->{fix2})");
    let fix2_p = must_ref(&mut pangine, "{fix2}");
    let legacy_repo = pangine.reference_entity("legacy-vst");
    let legacy_view = pangine.answer_view(&fix2_p).expect("linked legacy answer");
    let legacy_r2 = legacy_view.continuation_probabilities(&mut pangine, &legacy_repo).expect("R2 legacy continuation");
    assert!(legacy_r2[&legacy_id].as_f64() > 0.85, "R2 after consolidate must preserve [pin-legacy-sdk] on <legacy-vst>: {}", legacy_r2[&legacy_id]);
}

#[test]
fn consolidate_handles_two_anchor_relation_prediction_clauses_without_panicking() {
    let mut pangine = Pangine::new();
    for i in 0..4 {
        must_ref(
            &mut pangine,
            &format!("{{kg}} ~= (<h{i}>->[isa]-><m{i}>)(<m{i}>->[affects]-><t{i}>)(<h{i}>->[noise]->[v{i}])(<h{i}>->[rel-to]-><t{i}>->[is]->[affects])"),
        );
        must_ref(&mut pangine, &format!("{{kg}} ~= (<t{i}>->[interacts]-><h{i}>)(<h{i}>->[noise]->[v{i}])(<h{i}>->[rel-to]-><t{i}>->[is]->[interacts])"));
    }
    let kg = pangine.reference_percept("kg");
    let summary = pangine.consolidate(&kg).expect("consolidate 2-anchor kg");
    assert!(summary.level1_schemas() >= 2, "expected 2-anchor schemas: {summary:?}");

    must_ref(&mut pangine, "{kg} @~ (<qh>->[isa]-><qm>)(<qm>->[affects]-><qt>)(<qh>->[rel-to]-><qt>->[is]->{rel})");
    let dist = readings(&mut pangine, "{rel}");
    assert_eq!(dist[0].0, "[affects]");
}

#[test]
fn degraded_partial_schema_does_not_suppress_closer_concrete_match() {
    let mut pangine = Pangine::new();
    // Six uniform positive molecules induce a single pure L1 schema requiring `[el]->[N]` and `[scale]->[rings3]`.
    for i in 0..6 {
        must_ref(
            &mut pangine,
            &format!(
                "{{mols}} ~= (<m{i}>->[center]-><c{i}>)(<c{i}>->[double]-><o{i}>)(<c{i}>->[el]->[N])(<m{i}>->[scale]->[rings3])(<m{i}>->[class]->[mutagenic])"
            ),
        );
    }
    // Two non-mutagenic molecules share the same 2-edge skeleton (`[center]`, `[double]`)
    // but carry `[el]->[C]` and `[scale]->[rings1]` (too few to form their own BIC schema).
    for i in 0..2 {
        must_ref(
            &mut pangine,
            &format!(
                "{{mols}} ~= (<n{i}>->[center]-><nc{i}>)(<nc{i}>->[double]-><no{i}>)(<nc{i}>->[el]->[C])(<n{i}>->[scale]->[rings1])(<n{i}>->[class]->[non-mutagenic])"
            ),
        );
    }

    let mols = pangine.reference_percept("mols");
    let summary = pangine.consolidate(&mols).expect("consolidate mols");
    assert!(summary.level1_schemas() >= 1, "expected mutagenic L1 schema: {summary:?}");

    // Querying a non-mutagenic molecule: the `[mutagenic]` schema misses 2 unary attributes
    // (`unmatched_clauses = 2`), so the closer concrete `[non-mutagenic]` matches must win.
    must_ref(&mut pangine, "{mols} @~ (<qm>->[center]-><qc>)(<qc>->[double]-><qo>)(<qc>->[el]->[C])(<qm>->[scale]->[rings1])(<qm>->[class]->{neg_out})");
    let neg_dist = readings(&mut pangine, "{neg_out}");
    assert_eq!(neg_dist[0].0, "[non-mutagenic]", "degraded partial schema must not override closer concrete match: {neg_dist:?}");
    let neg_out = must_ref(&mut pangine, "{neg_out}");
    let neg_poss = pangine.answer_view(&neg_out).unwrap().possibilities(&mut pangine).unwrap();
    let total_dedup: i64 = neg_poss.iter().map(|p| p.strength().count()).sum();
    assert_eq!(total_dedup, 8, "every concrete experience must be counted exactly once");

    // Querying a genuine `[mutagenic]` molecule still hits the exact-fit L1 schema.
    must_ref(&mut pangine, "{mols} @~ (<pm>->[center]-><pc>)(<pc>->[double]-><po>)(<pc>->[el]->[N])(<pm>->[scale]->[rings3])(<pm>->[class]->{pos_out})");
    let pos_dist = readings(&mut pangine, "{pos_out}");
    assert_eq!(pos_dist[0].0, "[mutagenic]");
    assert!(support_grades(&mut pangine, "{pos_out}")[0]
        .iter()
        .any(|grade| matches!(grade, CompletionGrade::SchemaL1 { unmatched_rels: 0, unmatched_clauses: 0, .. })));
}

#[test]
fn broad_low_coverage_schema_does_not_suppress_finer_concrete_partial_match() {
    let mut results = Vec::new();
    for partitions in [1_usize, 3_usize] {
        let mut pangine = Pangine::new();
        assert!(pangine.set_partitions(partitions));

        // Eight broad 1-edge examples induce a 1-edge `[isa] -> [general]` L1 schema,
        // balanced against four `[other]` examples so BIC retains the 1-edge rule.
        for i in 0..8 {
            must_ref(&mut pangine, &format!("{{kg}} ~= (<h{i}>->[isa]-><t{i}>)(<h{i}>->[rel-to]-><t{i}>->[is]->[general])"));
        }
        for i in 0..4 {
            must_ref(&mut pangine, &format!("{{kg}} ~= (<oh{i}>->[part-of]-><ot{i}>)(<oh{i}>->[rel-to]-><ot{i}>->[is]->[other])"));
        }
        // Two specific multi-edge examples add a 2-hop `[treats]->[prevents]` path -> `[specific]`.
        for i in 0..2 {
            must_ref(
                &mut pangine,
                &format!("{{kg}} ~= (<sh{i}>->[isa]-><st{i}>)(<sh{i}>->[treats]-><sm{i}>)(<sm{i}>->[prevents]-><st{i}>)(<sh{i}>->[rel-to]-><st{i}>->[is]->[specific])"),
            );
        }

        let kg = pangine.reference_percept("kg");
        let summary = pangine.consolidate(&kg).expect("consolidate kg");
        assert!(summary.level1_schemas() >= 2, "expected broad L1 schemas: {summary:?}");

        // Query has all 3 edges (`[isa]` + `[treats]` + `[prevents]`): the broad 1-edge schema
        // leaves 2 query edges unmatched (`unmatched_rels = 2`), so concrete 3-edge matches win.
        must_ref(&mut pangine, "{kg} @~ (<qh>->[isa]-><qt>)(<qh>->[treats]-><qm>)(<qm>->[prevents]-><qt>)(<qh>->[rel-to]-><qt>->[is]->{rel})");
        let dist = readings(&mut pangine, "{rel}");
        assert_eq!(dist[0].0, "[specific]", "broad 1-edge schema must not suppress 3-edge concrete match (partitions={partitions}): {dist:?}");
        let rel = must_ref(&mut pangine, "{rel}");
        let poss = pangine.answer_view(&rel).unwrap().possibilities(&mut pangine).unwrap();
        let total_dedup: i64 = poss.iter().map(|p| p.strength().count()).sum();
        assert_eq!(total_dedup, 14, "every concrete experience must be counted exactly once");
        results.push(pangine.debug_console_command("inspect {rel}"));
    }
    assert_eq!(results[0], results[1], "mixed schema + concrete fallback must be partition-invariant");
}

fn support_grades(pangine: &mut Pangine, projection: &str) -> Vec<Vec<CompletionGrade>> {
    let projection = must_ref(pangine, projection);
    let view = pangine.answer_view(&projection).expect("linked answer");
    let possibilities = view.possibilities(pangine).expect("inspectable answer");
    possibilities.iter().map(|possibility| possibility.support().iter().map(|support| support.grade()).collect()).collect()
}

fn readings(pangine: &mut Pangine, projection: &str) -> Vec<(String, f64)> {
    let projection = must_ref(pangine, projection);
    let view = pangine.answer_view(&projection).expect("linked answer");
    let possibilities = view.possibilities(pangine).expect("inspectable answer");
    possibilities.iter().map(|possibility| (pangine.format_concept(possibility.value(), false), possibility.probability().as_f64())).collect()
}

fn must_ref(pangine: &mut Pangine, input: &str) -> ConceptId {
    pangine
        .reference_concept(input)
        .unwrap_or_else(|error| panic!("failed to parse {input:?}: {error}"))
        .unwrap_or_else(|| panic!("expected non-null Concept for {input:?}"))
}

// Reads each value's probability as an exact reduced fraction.
fn fractions(pangine: &mut Pangine, projection: &str) -> std::collections::BTreeMap<String, (i128, i128)> {
    let projection = must_ref(pangine, projection);
    let view = pangine.answer_view(&projection).expect("linked answer");
    let possibilities = view.possibilities(pangine).expect("inspectable answer");
    possibilities
        .iter()
        .map(|possibility| (pangine.format_concept(possibility.value(), false), possibility.probability().fraction().expect("an exact probability")))
        .collect()
}

fn add((a, b): (i128, i128), (c, d): (i128, i128)) -> (i128, i128) {
    let (numerator, denominator) = (a * d + c * b, b * d);
    let divisor = greatest_common_divisor(numerator, denominator);
    (numerator / divisor, denominator / divisor)
}

fn greatest_common_divisor(mut left: i128, mut right: i128) -> i128 {
    while right != 0 {
        (left, right) = (right, left % right);
    }
    left
}

// A small seeded generator (splitmix64), so every generated case repeats.
fn next(state: &mut u64) -> usize {
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut value = *state;
    value = (value ^ (value >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    value = (value ^ (value >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (value ^ (value >> 31)) as usize
}

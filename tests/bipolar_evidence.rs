//! Integration tests for bipolar `(pos, neg)` evidence, `~-` negative
//! experiences, noisy-AND joins, `@+=`/`@-=` bipolar adjustments, graph
//! transport round-trips, and partition invariance.

use pangine::{BipolarEvidence, EpistemicStatus, Pangine, ParseError, Relevance};
use std::collections::BTreeMap;

fn run(pangine: &mut Pangine, script: &str) {
    pangine.reference_concept(script).unwrap_or_else(|error| panic!("script `{script}` failed: {error}"));
}

fn read_possibility_evidence(pangine: &mut Pangine, percept_name: &str) -> BTreeMap<String, BipolarEvidence> {
    let percept = pangine.reference_percept(percept_name);
    let view = pangine.answer_view(&percept).expect("linked answer view");
    view.possibilities(pangine)
        .expect("answer possibilities")
        .into_iter()
        .map(|possibility| (pangine.format_concept(possibility.value(), false), possibility.evidence()))
        .collect()
}

#[test]
fn negative_experience_preserves_bipolar_counts_without_breaking_concept_algebra() {
    let mut pangine = Pangine::new();

    // Plain Concept algebra still cancels [A]![A] to empty [].
    assert_eq!(pangine.reference_concept("[A]![A]").unwrap(), None);
    run(&mut pangine, "{plain} = [A]; {plain} -= [A]");
    assert_eq!(pangine.reference_concept("${plain}").unwrap(), None);

    // Global read-only Percept rejects `~-`, matching `~=`.
    assert!(matches!(pangine.reference_concept("{*} ~- [A]"), Err(ParseError::InvalidSyntax)));

    // `{m} ~- []` is a no-op returning the current value.
    run(&mut pangine, "{m} ~= [alpha]->[ok]");
    let before = pangine.reference_concept("${m}").unwrap();
    assert_eq!(pangine.reference_concept("{m} ~- []").unwrap(), before);

    // Balanced confirming and refuting observations remain Conflicted (25, 25),
    // distinct from Unknown (0, 0), even though plain Concept materialization cancels to [].
    for _ in 0..25 {
        run(&mut pangine, "{conflict} ~= [rule]->[flaky]");
        run(&mut pangine, "{conflict} ~- [rule]->[flaky]");
    }
    let conflict = pangine.reference_percept("conflict");
    assert_eq!(pangine.get_value(&conflict), None, "plain materialized Concept cancels net-zero conflict");
    let entries = pangine.get_bipolar_evidence_map(&conflict);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].0, BipolarEvidence::new(25, 25));
    assert_eq!(entries[0].0.status(), EpistemicStatus::Conflicted);
    assert_eq!(pangine.format_concept(&entries[0].1, false), "[rule]->[flaky]");

    // Questioning a memory with only a net-zero conflicted entry still matches
    // and exposes exact (25, 25) bipolar evidence on possibility, support, and source.
    run(&mut pangine, "{conflict} @ [rule]->{out}");
    let out = pangine.reference_percept("out");
    let view = pangine.answer_view(&out).expect("conflicted answer stays linked");
    let possibilities = view.possibilities(&mut pangine).expect("possibilities");
    assert_eq!(possibilities.len(), 1);
    assert_eq!(pangine.format_concept(possibilities[0].value(), false), "[flaky]");
    assert_eq!(possibilities[0].strength(), Relevance::EMPTY);
    assert_eq!(possibilities[0].evidence(), BipolarEvidence::new(25, 25));
    assert_eq!(possibilities[0].evidence().status(), EpistemicStatus::Conflicted);
    assert_eq!(possibilities[0].support().len(), 1);
    assert_eq!(possibilities[0].support()[0].evidence(), BipolarEvidence::new(25, 25));
    assert_eq!(possibilities[0].support()[0].sources()[0].evidence(), BipolarEvidence::new(25, 25));

    // Nested current-value Percepts evaluate inside `~-`, just like `~=`.
    run(&mut pangine, "{action} = [retry]; {log} ~- [err]->{action}");
    let log = pangine.reference_percept("log");
    let log_entries = pangine.get_bipolar_evidence_map(&log);
    assert_eq!(log_entries.len(), 1);
    assert_eq!(log_entries[0].0, BipolarEvidence::negative(1));
    assert_eq!(log_entries[0].0.status(), EpistemicStatus::Demoted);
    assert_eq!(pangine.format_concept(&log_entries[0].1, false), "[err]->[retry]");
}

#[test]
fn noisy_and_join_prevents_double_negative_inversion_and_multiplies_reliability() {
    let mut pangine = Pangine::new();

    // Failing 2-hop chain: (0, 5) joined with (0, 5) must stay Demoted (0, 25),
    // never inverting into positive +25.
    for _ in 0..5 {
        run(&mut pangine, "{chain} ~- [start]->[bad]");
        run(&mut pangine, "{chain} ~- [bad]->[end]");
    }
    // Reliable 2-hop chain: (9, 1) joined with (9, 1) => (81, 19) (0.9 * 0.9 = 0.81).
    for _ in 0..9 {
        run(&mut pangine, "{chain} ~= [start]->[good]");
        run(&mut pangine, "{chain} ~= [good]->[end]");
    }
    run(&mut pangine, "{chain} ~- [start]->[good]");
    run(&mut pangine, "{chain} ~- [good]->[end]");
    // Conflicted 2-hop chain: (1, 1) joined with (1, 1) => (1, 3) (0.5 * 0.5 = 0.25).
    run(&mut pangine, "{chain} ~= [start]->[coin]; {chain} ~- [start]->[coin]");
    run(&mut pangine, "{chain} ~= [coin]->[end]; {chain} ~- [coin]->[end]");

    // Single-question multi-clause join.
    run(&mut pangine, "{chain} @ ([start]->{mid})({mid}->[end])");
    let joined = read_possibility_evidence(&mut pangine, "mid");
    assert_eq!(joined.get("[bad]"), Some(&BipolarEvidence::new(0, 25)));
    assert_eq!(joined.get("[bad]").unwrap().status(), EpistemicStatus::Demoted);
    assert_eq!(joined.get("[good]"), Some(&BipolarEvidence::new(81, 19)));
    assert_eq!(joined.get("[good]").unwrap().status(), EpistemicStatus::Supported);
    assert_eq!(joined.get("[coin]"), Some(&BipolarEvidence::new(1, 3)));
    assert_eq!(joined.get("[coin]").unwrap().status(), EpistemicStatus::Demoted);

    // Cross-answer linked join over two separate memories produces the exact same bipolar join.
    for _ in 0..5 {
        run(&mut pangine, "{hop1} ~- [start]->[bad]");
        run(&mut pangine, "{hop2} ~- [bad]->[end]");
    }
    for _ in 0..9 {
        run(&mut pangine, "{hop1} ~= [start]->[good]");
        run(&mut pangine, "{hop2} ~= [good]->[end]");
    }
    run(&mut pangine, "{hop1} ~- [start]->[good]");
    run(&mut pangine, "{hop2} ~- [good]->[end]");
    run(&mut pangine, "{hop1} @ [start]->{bridge}; {hop2} @ {bridge}->{finish}");
    let linked = read_possibility_evidence(&mut pangine, "bridge");
    assert_eq!(linked.get("[bad]"), Some(&BipolarEvidence::new(0, 25)));
    assert_eq!(linked.get("[good]"), Some(&BipolarEvidence::new(81, 19)));
}

#[test]
fn answer_adjustments_accumulate_and_invert_bipolar_evidence() {
    let mut pangine = Pangine::new();

    for _ in 0..5 {
        run(&mut pangine, "{base} ~= [pos]->[left]");
    }
    for _ in 0..4 {
        run(&mut pangine, "{base} ~= [pos]->[right]");
    }
    run(&mut pangine, "{base} ~- [pos]->[right]");

    // Positive and negative adjustment pools.
    for _ in 0..3 {
        run(&mut pangine, "{losses} ~= [pos]->[left]");
    }
    for _ in 0..2 {
        run(&mut pangine, "{mixed} ~= [pos]->[right]");
    }
    for _ in 0..5 {
        run(&mut pangine, "{mixed} ~- [pos]->[right]");
    }
    for _ in 0..2 {
        run(&mut pangine, "{bonus} ~= [pos]->[left]");
    }
    run(&mut pangine, "{bonus} ~- [pos]->[left]");

    run(&mut pangine, "{base} @ [pos]->{move}");
    run(&mut pangine, "{losses} @ [pos]->{lost-move}");
    run(&mut pangine, "{mixed} @ [pos]->{mixed-move}");
    run(&mut pangine, "{bonus} @ [pos]->{bonus-move}");

    // `@-=` inverts matching adjustment evidence:
    // - [left]: base (5, 0) + invert(3, 0) = (5, 3)
    // - [right]: base (4, 1) + invert(2, 5) = (9, 3)
    run(&mut pangine, "{move} @-= {lost-move}");
    run(&mut pangine, "{move} @-= {mixed-move}");
    // `@+=` adds matching adjustment evidence directly:
    // - [left]: (5, 3) + (2, 1) = (7, 4)
    run(&mut pangine, "{move} @+= {bonus-move}");
    // Repeating identical adjustments stays idempotent.
    run(&mut pangine, "{move} @-= {lost-move}; {move} @+= {bonus-move}");

    let adjusted = read_possibility_evidence(&mut pangine, "move");
    assert_eq!(adjusted.get("[left]"), Some(&BipolarEvidence::new(7, 4)));
    assert_eq!(adjusted.get("[right]"), Some(&BipolarEvidence::new(9, 3)));
}

#[test]
fn bipolar_answer_survives_graph_transport_roundtrip() {
    let mut source_engine = Pangine::new();
    for _ in 0..5 {
        run(&mut source_engine, "{mem} ~= [k]->[strong]");
    }
    for _ in 0..2 {
        run(&mut source_engine, "{mem} ~- [k]->[strong]");
    }
    for _ in 0..4 {
        run(&mut source_engine, "{mem} ~= [k]->[split]");
        run(&mut source_engine, "{mem} ~- [k]->[split]");
    }
    for _ in 0..3 {
        run(&mut source_engine, "{mem} ~- [k]->[weak]");
    }
    for _ in 0..2 {
        run(&mut source_engine, "{penalty} ~= [k]->[strong]");
    }
    run(&mut source_engine, "{mem} @ [k]->{choice}");
    run(&mut source_engine, "{penalty} @ [k]->{pen}");
    run(&mut source_engine, "{choice} @-= {pen}");

    let expected = read_possibility_evidence(&mut source_engine, "choice");
    assert_eq!(expected.get("[strong]"), Some(&BipolarEvidence::new(5, 4)));
    assert_eq!(expected.get("[split]"), Some(&BipolarEvidence::new(4, 4)));
    assert_eq!(expected.get("[weak]"), Some(&BipolarEvidence::new(0, 3)));

    // Verify identical round-trip across PartialAnswer encode -> export_graph ->
    // import_graph -> PartialAnswer decode in a partitioned engine.
    let mut partitioned = Pangine::new();
    assert!(partitioned.set_partitions(3));
    for _ in 0..5 {
        run(&mut partitioned, "{mem} ~= [k]->[strong]");
    }
    for _ in 0..2 {
        run(&mut partitioned, "{mem} ~- [k]->[strong]");
    }
    for _ in 0..4 {
        run(&mut partitioned, "{mem} ~= [k]->[split]");
        run(&mut partitioned, "{mem} ~- [k]->[split]");
    }
    for _ in 0..3 {
        run(&mut partitioned, "{mem} ~- [k]->[weak]");
    }
    for _ in 0..2 {
        run(&mut partitioned, "{penalty} ~= [k]->[strong]");
    }
    run(&mut partitioned, "{mem} @ [k]->{choice}");
    run(&mut partitioned, "{penalty} @ [k]->{pen}");
    run(&mut partitioned, "{choice} @-= {pen}");

    let roundtripped = read_possibility_evidence(&mut partitioned, "choice");
    assert_eq!(roundtripped, expected);
}

#[test]
fn bipolar_experience_joins_and_drop_partition_are_invariant_across_partitions() {
    #[derive(Debug, PartialEq, Eq)]
    struct PartitionSnapshot {
        memory_map: Vec<(BipolarEvidence, String)>,
        exact_joined: BTreeMap<String, BipolarEvidence>,
        graded_joined: BTreeMap<String, BipolarEvidence>,
    }

    fn run_workload(partitions: usize, divide_before: bool) -> PartitionSnapshot {
        let mut pangine = Pangine::new();
        if divide_before {
            assert!(pangine.set_partitions(partitions));
        }

        for _ in 0..4 {
            run(&mut pangine, "{m} ~= [a]->[b]");
            run(&mut pangine, "{m} ~= [b]->[c]");
        }
        run(&mut pangine, "{m} ~- [a]->[b]");
        for _ in 0..3 {
            run(&mut pangine, "{m} ~= [a]->[x]");
            run(&mut pangine, "{m} ~- [a]->[x]");
            run(&mut pangine, "{m} ~= [x]->[c]");
            run(&mut pangine, "{m} ~- [x]->[c]");
        }
        for _ in 0..5 {
            run(&mut pangine, "{m} ~- [a]->[z]");
            run(&mut pangine, "{m} ~- [z]->[c]");
        }
        for _ in 0..2 {
            run(&mut pangine, "{pen} ~= [b]");
        }

        if !divide_before {
            assert!(pangine.set_partitions(partitions));
        }

        let memory = pangine.reference_percept("m");
        let memory_map =
            pangine.get_bipolar_evidence_map(&memory).into_iter().map(|(ev, concept)| (ev, pangine.format_concept(&concept, false))).collect::<Vec<_>>();

        run(&mut pangine, "{m} @ ([a]->{mid})({mid}->[c])");
        run(&mut pangine, "{pen} @ {p}");
        run(&mut pangine, "{mid} @-= {p}");
        let exact_joined = read_possibility_evidence(&mut pangine, "mid");

        run(&mut pangine, "{m} @~ ([a]->{gmid})({gmid}->[c])");
        let graded_joined = read_possibility_evidence(&mut pangine, "gmid");

        PartitionSnapshot { memory_map, exact_joined, graded_joined }
    }

    let baseline = run_workload(1, true);
    // Sanity check exact noisy-AND + adjustment values on baseline:
    // - [b]: (4, 1) join (4, 0) = (16, 4), then @-= (2, 0) => (16, 6)
    // - [x]: (3, 3) join (3, 3) = (9, 27)
    // - [z]: (0, 5) join (0, 5) = (0, 25)
    assert_eq!(baseline.exact_joined.get("[b]"), Some(&BipolarEvidence::new(16, 6)));
    assert_eq!(baseline.exact_joined.get("[x]"), Some(&BipolarEvidence::new(9, 27)));
    assert_eq!(baseline.exact_joined.get("[z]"), Some(&BipolarEvidence::new(0, 25)));

    for partitions in [2, 3, 7] {
        assert_eq!(run_workload(partitions, true), baseline, "divide before with {partitions} partitions");
        assert_eq!(run_workload(partitions, false), baseline, "divide after with {partitions} partitions");
    }

    // Verify `drop_partition` preserves exact bipolar counts (including net-zero
    // conflicted entries) for every experience on surviving partitions.
    let mut pangine = Pangine::new();
    assert!(pangine.set_partitions(3));
    for _ in 0..2 {
        run(&mut pangine, "{m} ~= [alpha]->[split]");
        run(&mut pangine, "{m} ~- [alpha]->[split]");
    }
    for _ in 0..3 {
        run(&mut pangine, "{m} ~- [beta]->[fail]");
    }
    for _ in 0..4 {
        run(&mut pangine, "{m} ~= [gamma]->[win]");
    }
    run(&mut pangine, "{m} ~- [gamma]->[win]");

    let split_concept = pangine.reference_concept("[alpha]->[split]").unwrap().unwrap();
    let fail_concept = pangine.reference_concept("[beta]->[fail]").unwrap().unwrap();
    let win_concept = pangine.reference_concept("[gamma]->[win]").unwrap().unwrap();
    let split_part = pangine.partition_of(&split_concept).unwrap();
    let other_part = (split_part + 1) % 3;

    // Dropping a different partition keeps the conflicted (2, 2) entry intact!
    assert!(pangine.drop_partition(other_part));
    let memory = pangine.reference_percept("m");
    let remaining: BTreeMap<String, BipolarEvidence> =
        pangine.get_bipolar_evidence_map(&memory).into_iter().map(|(ev, concept)| (pangine.format_concept(&concept, false), ev)).collect();
    assert_eq!(remaining.get("[alpha]->[split]"), Some(&BipolarEvidence::new(2, 2)));
    for (concept, expected_ev) in [(&fail_concept, BipolarEvidence::negative(3)), (&win_concept, BipolarEvidence::new(4, 1))] {
        let spelling = pangine.format_concept(concept, false);
        if pangine.partition_of(concept).unwrap() == other_part {
            assert!(!remaining.contains_key(&spelling));
        } else {
            assert_eq!(remaining.get(&spelling), Some(&expected_ev));
        }
    }

    // Querying after drop_partition still sees the surviving conflicted entry!
    run(&mut pangine, "{m} @ [alpha]->{out}");
    let after_drop = read_possibility_evidence(&mut pangine, "out");
    assert_eq!(after_drop.get("[split]"), Some(&BipolarEvidence::new(2, 2)));
}

#[test]
fn bipolar_choice_uses_beta_mean_and_conservative_wilson_lcb() {
    let mut pangine = Pangine::new();

    // Proven (98, 2) -> Beta(99, 3) mean = 33/34 (~0.971) beats lucky (1, 0) -> Beta(2, 1) mean = 2/3 (~0.667).
    for _ in 0..98 {
        run(&mut pangine, "{arms} ~= [k]->[proven]");
    }
    for _ in 0..2 {
        run(&mut pangine, "{arms} ~- [k]->[proven]");
    }
    run(&mut pangine, "{arms} ~= [k]->[lucky]");
    run(&mut pangine, "{arms} @ [k]->{pick}");

    let pick = pangine.reference_percept("pick");
    let view = pangine.answer_view(&pick).expect("bipolar answer view");
    assert!(view.is_bipolar());
    let bipolar = view.bipolar_possibilities(&mut pangine).expect("bipolar possibilities");
    assert_eq!(pangine.format_concept(bipolar[0].value(), false), "[proven]");
    assert_eq!(bipolar[0].probability().fraction(), Some((33, 34)));
    assert_eq!(bipolar[0].status(), EpistemicStatus::Supported);
    assert_eq!(pangine.format_concept(bipolar[1].value(), false), "[lucky]");
    assert_eq!(bipolar[1].probability().fraction(), Some((2, 3)));
    assert!(bipolar[0].beta_variance() < bipolar[1].beta_variance() / 10.0);
    let chosen = view.choose(&mut pangine).unwrap();
    assert_eq!(pangine.format_concept(chosen.selected(), false), "[proven]");
    let conservative = view.choose_conservative(&mut pangine, 1.96).unwrap();
    assert_eq!(pangine.format_concept(conservative.selected(), false), "[proven]");

    // Beta mean vs. Wilson LCB divergence:
    // - [steady]: (18, 2) => Beta mean = 19/22 (~0.864), Wilson LCB(1.96) ~ 0.699
    // - [small]:  (6, 0)  => Beta mean = 7/8   (0.875),  Wilson LCB(1.96) ~ 0.610
    for _ in 0..18 {
        run(&mut pangine, "{risk} ~= [k]->[steady]");
    }
    for _ in 0..2 {
        run(&mut pangine, "{risk} ~- [k]->[steady]");
    }
    for _ in 0..6 {
        run(&mut pangine, "{risk} ~= [k]->[small]");
    }
    run(&mut pangine, "{risk} @ [k]->{rpick}");
    let rpick = pangine.reference_percept("rpick");
    let rview = pangine.answer_view(&rpick).expect("risk answer view");
    let rbest = rview.choose(&mut pangine).unwrap();
    assert_eq!(pangine.format_concept(rbest.selected(), false), "[small]");
    let rcons = rview.choose_conservative(&mut pangine, 1.96).unwrap();
    assert_eq!(pangine.format_concept(rcons.selected(), false), "[steady]");

    // Pure-failure memory never resigns: `^` picks the least-refuted option.
    for _ in 0..5 {
        run(&mut pangine, "{losses} ~- [k]->[terrible]");
    }
    for _ in 0..2 {
        run(&mut pangine, "{losses} ~- [k]->[less-bad]");
    }
    run(&mut pangine, "{losses} @ [k]->{lpick}");
    let chosen = pangine.reference_concept("^{lpick}").unwrap().expect("bipolar choice does not resign");
    assert_eq!(pangine.format_concept(&chosen, false), "[less-bad]");
}

#[test]
fn hierarchical_beta_witten_bell_pools_across_grades_and_overrides_on_local_failures() {
    let mut pangine = Pangine::new();

    // Similar context [ctx-old] (distance 1 from [ctx-new]) strongly favors [fix-a] over [fix-b].
    for _ in 0..10 {
        run(&mut pangine, "{m} ~= [ctx-old]->[err]->[fix-a]");
    }
    run(&mut pangine, "{m} ~= [ctx-old]->[err]->[fix-b]");
    for _ in 0..9 {
        run(&mut pangine, "{m} ~- [ctx-old]->[err]->[fix-b]");
    }

    // Fresh local context [ctx-new]: inherits coarse prior favoring [fix-a].
    run(&mut pangine, "{m} @~ [ctx-new]->[err]->{out}");
    let out = pangine.reference_percept("out");
    let before = pangine.answer_view(&out).expect("graded bipolar view");
    assert!(before.is_bipolar());
    let before_list = before.bipolar_possibilities(&mut pangine).expect("graded bipolar possibilities");
    assert_eq!(pangine.format_concept(before_list[0].value(), false), "[fix-a]");
    assert!(before_list[0].beta_mean() > 0.85, "expected high inherited mean, got {}", before_list[0].beta_mean());
    assert!(before_list[1].beta_mean() < 0.25, "expected low inherited mean, got {}", before_list[1].beta_mean());
    let before_pick = pangine.reference_concept("^{out}").unwrap().unwrap();
    assert_eq!(pangine.format_concept(&before_pick, false), "[fix-a]");

    // 3 local exact failures on [fix-a] and 3 local exact wins on [fix-b] override the 10-case coarse prior.
    for _ in 0..3 {
        run(&mut pangine, "{m} ~- [ctx-new]->[err]->[fix-a]");
        run(&mut pangine, "{m} ~= [ctx-new]->[err]->[fix-b]");
    }
    run(&mut pangine, "{m} @~ [ctx-new]->[err]->{out}");
    let after = pangine.answer_view(&out).expect("updated graded bipolar view");
    let after_list = after.bipolar_possibilities(&mut pangine).expect("updated possibilities");
    assert_eq!(pangine.format_concept(after_list[0].value(), false), "[fix-b]");
    assert!(after_list[0].beta_mean() > 0.60, "local wins should lift [fix-b], got {}", after_list[0].beta_mean());
    assert!(after_list[1].beta_mean() < 0.45, "local failures should demote [fix-a], got {}", after_list[1].beta_mean());
    let after_pick = pangine.reference_concept("^{out}").unwrap().unwrap();
    assert_eq!(pangine.format_concept(&after_pick, false), "[fix-b]");
}

#[test]
fn thompson_sampling_adapts_on_stationary_and_shifting_bandits() {
    fn next_unit(state: &mut u64) -> f64 {
        *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = *state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^= z >> 31;
        ((z >> 11) as f64) / ((1_u64 << 53) as f64)
    }

    // 1) Stationary 4-arm bandit: true rates [0.15, 0.30, 0.50, 0.85].
    let stationary_rates = [0.15_f64, 0.30, 0.50, 0.85];
    let mut stationary_hits = 0_usize;
    let mut stationary_total = 0_usize;
    for seed in 0..8_u64 {
        let mut pangine = Pangine::new();
        pangine.set_sample_seed(seed);
        let mut env_rng = 0xCAFE_0000 + seed;
        // Seed each arm with one initial trial (balanced 1 win + 1 loss) so bipolar mode is active from round 0.
        for arm in 0..4 {
            run(&mut pangine, &format!("{{bandit}} ~= [play]->[a{arm}]; {{bandit}} ~- [play]->[a{arm}]"));
        }
        for round in 0..160 {
            run(&mut pangine, "{bandit} @ [play]->{pick}");
            let chosen = pangine.reference_concept("^~{pick}").unwrap().expect("Thompson draw");
            let name = pangine.format_concept(&chosen, false);
            let arm: usize = name.trim_start_matches("[a").trim_end_matches(']').parse().expect("arm index");
            if round >= 120 {
                stationary_total += 1;
                if arm == 3 {
                    stationary_hits += 1;
                }
            }
            if next_unit(&mut env_rng) < stationary_rates[arm] {
                run(&mut pangine, &format!("{{bandit}} ~= [play]->[a{arm}]"));
            } else {
                run(&mut pangine, &format!("{{bandit}} ~- [play]->[a{arm}]"));
            }
        }
    }
    let stationary_acc = stationary_hits as f64 / stationary_total as f64;
    assert!(stationary_acc > 0.75, "expected >75% stationary optimal-arm rate, got {:.1}%", stationary_acc * 100.0);

    // 2) Shifting / stale-fix bandit: [a0] starts at 0.85 for 60 rounds, then drops to 0.05 while [a1] rises to 0.85.
    let mut shift_hits = 0_usize;
    let mut shift_total = 0_usize;
    for seed in 0..8_u64 {
        let mut pangine = Pangine::new();
        pangine.set_sample_seed(100 + seed);
        let mut env_rng = 0xBEEF_0000 + seed;
        for arm in 0..4 {
            run(&mut pangine, &format!("{{bandit}} ~= [play]->[a{arm}]; {{bandit}} ~- [play]->[a{arm}]"));
        }
        for round in 0..200 {
            let rates = if round < 60 { [0.85_f64, 0.25, 0.20, 0.15] } else { [0.05_f64, 0.85, 0.20, 0.15] };
            run(&mut pangine, "{bandit} @ [play]->{pick}");
            let chosen = pangine.reference_concept("^~{pick}").unwrap().expect("Thompson draw");
            let name = pangine.format_concept(&chosen, false);
            let arm: usize = name.trim_start_matches("[a").trim_end_matches(']').parse().expect("arm index");
            if round >= 160 {
                shift_total += 1;
                if arm == 1 {
                    shift_hits += 1;
                }
            }
            if next_unit(&mut env_rng) < rates[arm] {
                run(&mut pangine, &format!("{{bandit}} ~= [play]->[a{arm}]"));
            } else {
                run(&mut pangine, &format!("{{bandit}} ~- [play]->[a{arm}]"));
            }
        }
    }
    let shift_acc = shift_hits as f64 / shift_total as f64;
    assert!(shift_acc > 0.70, "expected >70% post-shift recovery rate, got {:.1}%", shift_acc * 100.0);
}

#[test]
fn single_memory_bipolar_menace_plays_without_resignations() {
    const LINES: [[usize; 3]; 8] = [[0, 1, 2], [3, 4, 5], [6, 7, 8], [0, 3, 6], [1, 4, 7], [2, 5, 8], [0, 4, 8], [2, 4, 6]];

    fn winner(board: &[u8; 9]) -> Option<u8> {
        LINES.iter().find_map(|&[a, b, c]| (board[a] != 0 && board[a] == board[b] && board[b] == board[c]).then_some(board[a]))
    }

    fn tactical_x_move(board: &[u8; 9], rng: &mut u64) -> usize {
        // Take immediate win or block immediate loss; otherwise pick a legal cell deterministically.
        for target in [1_u8, 2_u8] {
            for cell in 0..9 {
                if board[cell] == 0 {
                    let mut next = *board;
                    next[cell] = target;
                    if winner(&next) == Some(target) {
                        return cell;
                    }
                }
            }
        }
        let legal: Vec<usize> = (0..9).filter(|&i| board[i] == 0).collect();
        *rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        legal[((*rng >> 33) as usize) % legal.len()]
    }

    fn board_spelling(board: &[u8; 9]) -> String {
        board
            .iter()
            .map(|&cell| match cell {
                1 => "[you]",
                2 => "[me]",
                _ => "[_]",
            })
            .collect::<Vec<_>>()
            .join("->")
    }

    let mut pangine = Pangine::new();
    pangine.set_sample_seed(7);
    let mut opp_rng = 0x1234_5678_u64;
    let mut resignations = 0_usize;
    let mut total_o_moves = 0_usize;

    for _game in 0..60 {
        let mut board = [0_u8; 9];
        let mut history: Vec<(String, usize)> = Vec::new();
        let mut turn = 1_u8; // Opponent X plays first; Pangine O plays second.

        while winner(&board).is_none() && board.contains(&0) {
            if turn == 1 {
                let mv = tactical_x_move(&board, &mut opp_rng);
                board[mv] = 1;
                turn = 2;
            } else {
                total_o_moves += 1;
                let pos = board_spelling(&board);
                let legal: Vec<usize> = (0..9).filter(|&i| board[i] == 0).collect();
                // Ensure every legal move exists in the single bipolar memory.
                for &cell in &legal {
                    let check = format!("{{ttt}} @ {pos}->[c{cell}]");
                    if pangine.reference_concept(&check).unwrap().is_none() {
                        run(&mut pangine, &format!("{{ttt}} ~= {pos}->[c{cell}]"));
                    }
                }
                run(&mut pangine, &format!("{{ttt}} @~ {pos}->{{move}}"));
                let picked = pangine.reference_concept("^~{move}").unwrap();
                let Some(chosen) = picked else {
                    resignations += 1;
                    break;
                };
                let name = pangine.format_concept(&chosen, false);
                let mv: usize = name.trim_start_matches("[c").trim_end_matches(']').parse().expect("cell index");
                // If graded generalization proposed an occupied square, fall back to exact `@` over legal moves.
                let mv = if board[mv] == 0 {
                    mv
                } else {
                    run(&mut pangine, &format!("{{ttt}} @ {pos}->{{move}}"));
                    let exact = pangine.reference_concept("^~{move}").unwrap().expect("exact bipolar move never resigns");
                    pangine.format_concept(&exact, false).trim_start_matches("[c").trim_end_matches(']').parse().expect("cell index")
                };
                assert_eq!(board[mv], 0);
                history.push((pos, mv));
                board[mv] = 2;
                turn = 1;
            }
        }

        let o_lost = winner(&board) == Some(1);
        for (pos, mv) in history {
            if o_lost {
                run(&mut pangine, &format!("{{ttt}} ~- {pos}->[c{mv}]"));
            } else {
                run(&mut pangine, &format!("{{ttt}} ~= {pos}->[c{mv}]"));
            }
        }
    }

    assert!(total_o_moves >= 120);
    assert_eq!(resignations, 0, "single-memory bipolar MENACE must never resign");
}

#[test]
fn seeded_thompson_draws_and_bipolar_graded_posteriors_are_invariant_across_partitions() {
    #[derive(Debug, PartialEq)]
    struct Transcript {
        posteriors: Vec<(String, BipolarEvidence, String, String, u64, u64)>,
        best: String,
        conservative: String,
        draws: Vec<String>,
        inspect_lines: Vec<String>,
    }

    fn run_for_partitions(partitions: usize) -> Transcript {
        let mut pangine = Pangine::new();
        assert!(pangine.set_partitions(partitions));
        pangine.set_sample_seed(1337);

        for _ in 0..7 {
            run(&mut pangine, "{m} ~= [ctx-a]->[err]->[fix-1]");
        }
        run(&mut pangine, "{m} ~- [ctx-a]->[err]->[fix-1]");
        for _ in 0..4 {
            run(&mut pangine, "{m} ~= [ctx-a]->[err]->[fix-2]");
            run(&mut pangine, "{m} ~- [ctx-a]->[err]->[fix-2]");
        }
        for _ in 0..5 {
            run(&mut pangine, "{m} ~- [ctx-a]->[err]->[fix-3]");
        }
        run(&mut pangine, "{m} ~- [ctx-b]->[err]->[fix-1]");
        run(&mut pangine, "{m} ~= [ctx-b]->[err]->[fix-2]");

        run(&mut pangine, "{m} @~ [ctx-b]->[err]->{out}");
        let out = pangine.reference_percept("out");
        let view = pangine.answer_view(&out).expect("graded bipolar view");
        let posteriors = view
            .bipolar_possibilities(&mut pangine)
            .expect("bipolar possibilities")
            .into_iter()
            .map(|p| {
                (
                    pangine.format_concept(p.value(), false),
                    p.evidence(),
                    p.probability().to_string(),
                    p.status().to_string(),
                    p.alpha().to_bits(),
                    p.beta().to_bits(),
                )
            })
            .collect();
        let best_choice = view.choose(&mut pangine).unwrap();
        let best = pangine.format_concept(best_choice.selected(), false);
        let conservative_choice = view.choose_conservative(&mut pangine, 1.96).unwrap();
        let conservative = pangine.format_concept(conservative_choice.selected(), false);

        let mut draws = Vec::new();
        for _ in 0..24 {
            let sampled = view.sample(&mut pangine).unwrap();
            draws.push(pangine.format_concept(sampled.selected(), false));
        }

        let inspect_lines = pangine.debug_console_command("inspect {out}").expect("inspect command").expect("inspect output");

        Transcript { posteriors, best, conservative, draws, inspect_lines }
    }

    let baseline = run_for_partitions(1);
    assert!(baseline.inspect_lines.iter().any(|line| line.contains("supported") || line.contains("conflicted") || line.contains("demoted")));
    for partitions in [2, 3, 7] {
        assert_eq!(run_for_partitions(partitions), baseline, "mismatch with {partitions} partitions");
    }
}

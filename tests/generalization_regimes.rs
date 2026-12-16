//! End-to-end verification of the Stage 2 Pangine 2.0 generalization and
//! calibration regimes directly against the production `Pangine` engine:
//! - Recurring-entity relational transfer (`M3`)
//! - Multi-motif compositional graphs with distractors and attribute safeguard (`M4` + `M6`)
//! - Second-order cross-relation transfer to unseen relation vocabularies (Level-2 schemas)
//! - Open-world novel outcome calibration (`R1`: Good-Turing escape)
//! - Exception-context skew calibration (`R2`: explicit Kneser-Ney continuation)

use pangine::{Pangine, SchemaTier};
use std::collections::{BTreeMap, BTreeSet};

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next_u64() as usize) % bound
    }

    fn unit_f64(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64) / ((1_u64 << 53) as f64)
    }

    fn bernoulli(&mut self, p: f64) -> bool {
        self.unit_f64() < p
    }
}

fn smoothed_log_loss_bits(p: f64, num_classes: usize) -> f64 {
    let eps = 1e-4_f64;
    let q = (1.0 - eps) * p.clamp(0.0, 1.0) + eps / (num_classes.max(1) as f64);
    -q.log2()
}

const MOTIF_ROLES: [&str; 4] = ["aggregator", "router", "combiner", "passthrough"];

#[derive(Clone, Copy)]
struct MotifVocab<'a> {
    primary: &'a str,
    secondary: &'a str,
    aux: &'a str,
}

const DEFAULT_VOCAB: MotifVocab<'static> = MotifVocab { primary: "edge", secondary: "skip", aux: "aux" };

fn motif_clause_string(motif: usize, nodes: &[String], kinds: &[&str], extra_distractors: usize, vocab: MotifVocab<'_>, rng: &mut Rng) -> String {
    let mut parts = Vec::new();
    for i in 0..6 {
        parts.push(format!("(<{}>->[kind]->[{}])", nodes[i], kinds[i]));
    }
    let MotifVocab { primary, secondary, aux } = vocab;
    let edges: [(usize, &str, usize); 6] = match motif {
        0 => [(3, primary, 1), (3, primary, 2), (1, primary, 0), (2, primary, 0), (0, primary, 4), (4, primary, 5)],
        1 => [(3, primary, 1), (5, primary, 2), (1, primary, 0), (2, primary, 0), (0, primary, 4), (4, secondary, 5)],
        2 => [(3, primary, 1), (1, secondary, 2), (1, primary, 0), (2, primary, 0), (0, primary, 4), (4, primary, 5)],
        _ => [(4, primary, 1), (3, primary, 2), (1, primary, 0), (2, primary, 0), (0, primary, 4), (4, primary, 5)],
    };
    for (u, rel, v) in edges {
        parts.push(format!("(<{}>->[{rel}]-><{}>)", nodes[u], nodes[v]));
    }
    for d in 0..extra_distractors {
        let extra = &nodes[6 + d];
        let kind = if rng.bernoulli(0.5) { "attn" } else { "mlp" };
        parts.push(format!("(<{extra}>->[kind]->[{kind}])"));
        parts.push(format!("(<{}>->[{aux}]-><{extra}>)", nodes[5]));
    }
    parts.concat()
}

fn sample_nodes(rng: &mut Rng, pool: usize, count: usize) -> Vec<String> {
    let mut chosen = Vec::with_capacity(count);
    while chosen.len() < count {
        let candidate = format!("v{}", rng.below(pool));
        if !chosen.contains(&candidate) {
            chosen.push(candidate);
        }
    }
    chosen
}

fn sample_noisy_class(rng: &mut Rng, true_class: usize) -> usize {
    if rng.bernoulli(0.9) {
        true_class
    } else {
        let mut r = rng.below(3);
        if r >= true_class {
            r += 1;
        }
        r
    }
}

fn answer_distribution(pangine: &mut Pangine, percept_name: &str) -> BTreeMap<String, f64> {
    let percept = pangine.reference_percept(percept_name);
    let Some(view) = pangine.answer_view(&percept) else {
        return BTreeMap::new();
    };
    let Some(possibilities) = view.possibilities(pangine) else {
        return BTreeMap::new();
    };
    possibilities.into_iter().map(|p| (pangine.format_concept(p.value(), false), p.probability().as_f64())).collect()
}

#[test]
fn regime_2_recurring_entity_relational_transfer_beats_prior_near_oracle() {
    let mut total_bits = 0.0;
    let mut total_hits = 0_usize;
    let mut total_queries = 0_usize;

    let sample_triple = |rng: &mut Rng| -> ([String; 3], bool) {
        let i0 = rng.below(8);
        let mut i1 = rng.below(7);
        if i1 >= i0 {
            i1 += 1;
        }
        let mut i2 = rng.below(6);
        let (lo, hi) = if i0 < i1 { (i0, i1) } else { (i1, i0) };
        if i2 >= lo {
            i2 += 1;
        }
        if i2 >= hi {
            i2 += 1;
        }
        let shared = rng.bernoulli(0.5);
        let e1 = format!("e{i0}");
        let e2 = if shared { e1.clone() } else { format!("e{i1}") };
        let e3 = format!("e{i2}");
        ([e1, e2, e3], shared)
    };

    for seed in 0..4 {
        let mut rng = Rng::new(0x2000 + seed);
        let mut pangine = Pangine::new();

        for _ in 0..64 {
            let ([e1, e2, e3], shared) = sample_triple(&mut rng);
            let label = if rng.bernoulli(if shared { 0.8 } else { 0.2 }) { "yes" } else { "no" };
            pangine.reference_concept(&format!("{{m}} ~= [rel]-><{e1}>-><{e2}>-><{e3}>->[{label}]")).unwrap();
        }

        for _ in 0..32 {
            let ([e1, e2, e3], shared) = sample_triple(&mut rng);
            let label = if rng.bernoulli(if shared { 0.8 } else { 0.2 }) { "[yes]" } else { "[no]" };
            pangine.reference_concept(&format!("{{m}} @~ [rel]-><{e1}>-><{e2}>-><{e3}>->{{out}}")).unwrap();
            let dist = answer_distribution(&mut pangine, "out");
            let p_target = dist.get(label).copied().unwrap_or(0.0);
            total_bits += smoothed_log_loss_bits(p_target, 2);
            let top = dist.iter().max_by(|l, r| l.1.total_cmp(r.1)).map(|(k, _)| k.as_str());
            if top == Some(label) {
                total_hits += 1;
            }
            total_queries += 1;
        }
    }

    let mean_bits = total_bits / total_queries as f64;
    let acc = total_hits as f64 / total_queries as f64;
    assert!(mean_bits < 0.85, "expected near-oracle log-loss on recurring entity transfer, got {mean_bits:.3}");
    assert!(acc > 0.72, "expected >72% accuracy on recurring entity transfer, got {acc:.3}");
}

#[test]
fn regime_4_multi_motif_graphs_with_distractors_and_attribute_safeguard() {
    // Part A (Regime 4B): 6-node motifs with 0..2 extra distractor nodes + noisy node kinds.
    let mut m4_hits = 0_usize;
    let mut m6_hits = 0_usize;
    let mut total_4b = 0_usize;

    for seed in 0..3 {
        let mut rng = Rng::new(0x4B00 + seed);
        let mut pangine = Pangine::new();

        for idx in 0..40 {
            let motif = idx % 4;
            let extras = rng.below(3);
            let nodes = sample_nodes(&mut rng, 14, 6 + extras);
            let kinds: Vec<&str> = (0..6).map(|_| if rng.bernoulli(0.5) { "attn" } else { "mlp" }).collect();
            let role = MOTIF_ROLES[sample_noisy_class(&mut rng, motif)];
            let premise = motif_clause_string(motif, &nodes, &kinds, extras, DEFAULT_VOCAB, &mut rng);
            pangine.reference_concept(&format!("{{m}} ~= {premise}(<{}>->[role]->[{role}])", nodes[0])).unwrap();
        }

        let mut queries = Vec::new();
        for idx in 0..16 {
            let motif = idx % 4;
            let extras = rng.below(3);
            let nodes = sample_nodes(&mut rng, 14, 6 + extras);
            let kinds: Vec<&str> = (0..6).map(|_| if rng.bernoulli(0.5) { "attn" } else { "mlp" }).collect();
            let role = format!("[{}]", MOTIF_ROLES[sample_noisy_class(&mut rng, motif)]);
            let premise = motif_clause_string(motif, &nodes, &kinds, extras, DEFAULT_VOCAB, &mut rng);
            queries.push((format!("{{m}} @~ {premise}(<{}>->[role]->{{out}})", nodes[0]), role));
        }

        // Unconsolidated M4 partial matching.
        for (q, target) in &queries {
            pangine.reference_concept(q).unwrap();
            let dist = answer_distribution(&mut pangine, "out");
            let top = dist.iter().max_by(|l, r| l.1.total_cmp(r.1)).map(|(k, _)| k.as_str());
            if top == Some(target.as_str()) {
                m4_hits += 1;
            }
            total_4b += 1;
        }

        // Consolidated M6 schema matching.
        let mem = pangine.reference_percept("m");
        let summary = pangine.consolidate(&mem).unwrap();
        assert!(summary.level1_schemas() >= 2, "expected L1 motif schemas: {summary:?}");
        for (q, target) in &queries {
            pangine.reference_concept(q).unwrap();
            let dist = answer_distribution(&mut pangine, "out");
            let top = dist.iter().max_by(|l, r| l.1.total_cmp(r.1)).map(|(k, _)| k.as_str());
            if top == Some(target.as_str()) {
                m6_hits += 1;
            }
        }
    }

    let m4_acc = m4_hits as f64 / total_4b as f64;
    let m6_acc = m6_hits as f64 / total_4b as f64;
    assert!(m4_acc > 0.70, "expected M4 >70% accuracy on Regime 4B with distractors, got {m4_acc:.3}");
    assert!(m6_acc > 0.78, "expected M6 >78% accuracy on Regime 4B with distractors, got {m6_acc:.3}");

    // Part B (Regime 4C): Attribute-relevant safeguard — class depends on BOTH
    // topology (Diamond vs Cycle3) AND `v0`'s `[kind]` (`attn` vs `mlp`).
    let mut hits_4c = 0_usize;
    let mut total_4c = 0_usize;
    for seed in 0..3 {
        let mut rng = Rng::new(0x4C00 + seed);
        let mut pangine = Pangine::new();

        for idx in 0..40 {
            let class = idx % 4;
            let motif = if class < 2 { 0 } else { 3 };
            let target_kind = if class % 2 == 0 { "attn" } else { "mlp" };
            let nodes = sample_nodes(&mut rng, 14, 6);
            let mut kinds: Vec<&str> = (0..6).map(|_| if rng.bernoulli(0.5) { "attn" } else { "mlp" }).collect();
            kinds[0] = target_kind;
            let role = MOTIF_ROLES[sample_noisy_class(&mut rng, class)];
            let premise = motif_clause_string(motif, &nodes, &kinds, 0, DEFAULT_VOCAB, &mut rng);
            pangine.reference_concept(&format!("{{m}} ~= {premise}(<{}>->[role]->[{role}])", nodes[0])).unwrap();
        }

        let mem = pangine.reference_percept("m");
        let summary = pangine.consolidate(&mem).unwrap();
        assert!(summary.level1_schemas() >= 3, "expected attribute-aware L1 schemas: {summary:?}");

        for idx in 0..16 {
            let class = idx % 4;
            let motif = if class < 2 { 0 } else { 3 };
            let target_kind = if class % 2 == 0 { "attn" } else { "mlp" };
            let nodes = sample_nodes(&mut rng, 14, 6);
            let mut kinds: Vec<&str> = (0..6).map(|_| if rng.bernoulli(0.5) { "attn" } else { "mlp" }).collect();
            kinds[0] = target_kind;
            let target = format!("[{}]", MOTIF_ROLES[sample_noisy_class(&mut rng, class)]);
            let premise = motif_clause_string(motif, &nodes, &kinds, 0, DEFAULT_VOCAB, &mut rng);
            pangine.reference_concept(&format!("{{m}} @~ {premise}(<{}>->[role]->{{out}})", nodes[0])).unwrap();
            let dist = answer_distribution(&mut pangine, "out");
            let top = dist.iter().max_by(|l, r| l.1.total_cmp(r.1)).map(|(k, _)| k.as_str());
            if top == Some(target.as_str()) {
                hits_4c += 1;
            }
            total_4c += 1;
        }
    }

    let acc_4c = hits_4c as f64 / total_4c as f64;
    assert!(acc_4c > 0.72, "expected M6 >72% accuracy on attribute-relevant Regime 4C (topology-only ceiling is 50%), got {acc_4c:.3}");
}

#[test]
fn regime_5_unseen_relation_vocabulary_transfer_via_level2_schemas() {
    let mut hits = 0_usize;
    let mut total_bits = 0.0;
    let mut total_queries = 0_usize;

    for seed in 0..3 {
        let mut rng = Rng::new(0x5000 + seed);
        let mut pangine = Pangine::new();

        for vocab in [MotifVocab { primary: "pipe", secondary: "bypass", aux: "aux_a" }, MotifVocab { primary: "flow", secondary: "leap", aux: "aux_b" }] {
            for idx in 0..24 {
                let motif = idx % 4;
                let nodes = sample_nodes(&mut rng, 14, 6);
                let kinds: Vec<&str> = (0..6).map(|_| if rng.bernoulli(0.5) { "attn" } else { "mlp" }).collect();
                let role = MOTIF_ROLES[sample_noisy_class(&mut rng, motif)];
                let premise = motif_clause_string(motif, &nodes, &kinds, 0, vocab, &mut rng);
                pangine.reference_concept(&format!("{{m}} ~= {premise}(<{}>->[role]->[{role}])", nodes[0])).unwrap();
            }
        }

        let mem = pangine.reference_percept("m");
        let summary = pangine.consolidate(&mem).unwrap();
        assert!(summary.level2_schemas() >= 2, "expected L2 cross-domain schemas: {summary:?}");
        assert!(pangine.schemas(&mem).iter().any(|s| s.tier() == SchemaTier::Level2));

        // Held-out Domain C (`[wire]` / `[jump]`): relation names never seen in training!
        let domain_c = MotifVocab { primary: "wire", secondary: "jump", aux: "aux_c" };
        for idx in 0..16 {
            let motif = idx % 4;
            let nodes = sample_nodes(&mut rng, 14, 6);
            let kinds: Vec<&str> = (0..6).map(|_| if rng.bernoulli(0.5) { "attn" } else { "mlp" }).collect();
            let target = format!("[{}]", MOTIF_ROLES[sample_noisy_class(&mut rng, motif)]);
            let premise = motif_clause_string(motif, &nodes, &kinds, 0, domain_c, &mut rng);
            pangine.reference_concept(&format!("{{m}} @~ {premise}(<{}>->[role]->{{out}})", nodes[0])).unwrap();
            let dist = answer_distribution(&mut pangine, "out");
            let p_target = dist.get(&target).copied().unwrap_or(0.0);
            total_bits += smoothed_log_loss_bits(p_target, 4);
            let top = dist.iter().max_by(|l, r| l.1.total_cmp(r.1)).map(|(k, _)| k.as_str());
            if top == Some(target.as_str()) {
                hits += 1;
            }
            total_queries += 1;
        }
    }

    let mean_bits = total_bits / total_queries as f64;
    let acc = hits as f64 / total_queries as f64;
    assert!(acc > 0.78, "expected >78% accuracy on unseen Domain C relations, got {acc:.3}");
    assert!(mean_bits < 1.10, "expected <1.10 bits on unseen Domain C relations (uniform prior is 2.00), got {mean_bits:.3}");
}

#[test]
fn regime_6_good_turing_novelty_escape_is_zero_on_closed_worlds_and_wins_open_worlds() {
    // Closed-world guarantee: every outcome seen >= 2 times -> n1 == 0 -> novelty == 0 and exact parity.
    let mut closed = Pangine::new();
    for i in 0..6 {
        let lbl = if i < 4 { "yes" } else { "no" };
        closed.reference_concept(&format!("{{m}} ~= [trial]-><e{i}>->[{lbl}]")).unwrap();
    }
    closed.reference_concept("{m} @~ [trial]-><q>->{out}").unwrap();
    let out = closed.reference_percept("out");
    let view = closed.answer_view(&out).unwrap();
    let ow = view.open_world_probabilities(&mut closed).unwrap();
    assert!(ow.novel().is_zero());
    assert_eq!(ow.novel().fraction(), Some((0, 1)));
    let poss: BTreeMap<_, _> = view.possibilities(&mut closed).unwrap().into_iter().map(|p| (p.value().clone(), p.probability())).collect();
    assert_eq!(ow.seen(), &poss, "closed world must match standard Witten-Bell bit-for-bit");

    // Open-world Regime 6: 15% of outcomes in every group are brand-new unseen values.
    let mut wb_bits = 0.0;
    let mut gt_bits = 0.0;
    let mut total_queries = 0_usize;

    for seed in 0..3 {
        let mut rng = Rng::new(0x6000 + seed);
        let mut pangine = Pangine::new();
        let mut seen_outcomes = BTreeSet::new();
        let mut novel_counter = 0_usize;
        let weights = [0.60_f64, 0.25_f64, 0.15_f64];

        let mut sample_outcome = |rng: &mut Rng, group: usize| -> (String, bool) {
            if rng.bernoulli(0.15) {
                novel_counter += 1;
                (format!("[novel_{novel_counter}]"), true)
            } else {
                let u = rng.unit_f64();
                let mut acc = 0.0;
                let mut picked = 2;
                for (i, &w) in weights.iter().enumerate() {
                    acc += w;
                    if u < acc {
                        picked = i;
                        break;
                    }
                }
                (format!("[g{group}_val{picked}]"), false)
            }
        };

        for i in 0..160 {
            let group = i % 8;
            let (outcome, _) = sample_outcome(&mut rng, group);
            seen_outcomes.insert(outcome.clone());
            pangine.reference_concept(&format!("{{obs}} ~= [obs]->[group_{group}]-><subj_{i}>->{outcome}")).unwrap();
        }
        let num_eval_classes = seen_outcomes.len() + 1;

        for i in 0..80 {
            let group = i % 8;
            let (outcome, is_gen_novel) = sample_outcome(&mut rng, group);
            let is_unseen = is_gen_novel || !seen_outcomes.contains(&outcome);
            pangine.reference_concept(&format!("{{obs}} @~ [obs]->[group_{group}]-><test_subj_{i}>->{{out}}")).unwrap();

            let out = pangine.reference_percept("out");
            let view = pangine.answer_view(&out).unwrap();
            let wb_dist: BTreeMap<String, f64> =
                view.possibilities(&mut pangine).unwrap().into_iter().map(|p| (pangine.format_concept(p.value(), false), p.probability().as_f64())).collect();
            let ow = view.open_world_probabilities(&mut pangine).unwrap();
            let gt_seen: BTreeMap<String, f64> = ow.seen().iter().map(|(k, v)| (pangine.format_concept(k, false), v.as_f64())).collect();

            let p_wb = if is_unseen { 0.0 } else { wb_dist.get(&outcome).copied().unwrap_or(0.0) };
            let p_gt = if is_unseen { ow.novel().as_f64() } else { gt_seen.get(&outcome).copied().unwrap_or(0.0) };
            wb_bits += smoothed_log_loss_bits(p_wb, num_eval_classes);
            gt_bits += smoothed_log_loss_bits(p_gt, num_eval_classes);
            total_queries += 1;
        }
    }

    let mean_wb = wb_bits / total_queries as f64;
    let mean_gt = gt_bits / total_queries as f64;
    assert!(mean_gt < mean_wb - 0.5, "Good-Turing must beat closed-world WB by >0.5 bits on open-world Regime 6 (wb={mean_wb:.3}, gt={mean_gt:.3})");
}

#[test]
fn regime_7_kneser_ney_continuation_beats_raw_pooling_and_preserves_familiar_exceptions() {
    let mut raw_fresh_bits = 0.0;
    let mut kn_fresh_bits = 0.0;
    let mut fresh_queries = 0_usize;

    let mut kn_fam_hits = 0_usize;
    let mut fam_queries = 0_usize;

    for seed in 0..3 {
        let mut rng = Rng::new(0x7000 + seed);
        let mut pangine = Pangine::new();

        let make_entities = |rng: &mut Rng| -> ([String; 2], bool) {
            let i0 = rng.below(24);
            let mut i1 = rng.below(23);
            if i1 >= i0 {
                i1 += 1;
            }
            let shared = rng.bernoulli(0.5);
            let e1 = format!("ent_{i0}");
            let e2 = if shared { e1.clone() } else { format!("ent_{i1}") };
            ([e1, e2], shared)
        };

        // 24 normal contexts x 6 episodes (80/20).
        for ctx_id in 0..24 {
            for _ in 0..6 {
                let (es, shared) = make_entities(&mut rng);
                let label = if rng.bernoulli(if shared { 0.8 } else { 0.2 }) { "yes" } else { "no" };
                pangine.reference_concept(&format!("{{t}} ~= [trial]-><norm_{ctx_id}>-><{}>-><{}>->[{label}]", es[0], es[1])).unwrap();
            }
        }
        // 3 recurring exception contexts x 48 episodes (20/80, inverted!).
        for ctx_id in 0..3 {
            for _ in 0..48 {
                let (es, shared) = make_entities(&mut rng);
                let label = if rng.bernoulli(if shared { 0.2 } else { 0.8 }) { "yes" } else { "no" };
                pangine.reference_concept(&format!("{{t}} ~= [trial]-><exc_{ctx_id}>-><{}>-><{}>->[{label}]", es[0], es[1])).unwrap();
            }
        }

        // Regime 7A: Fresh test contexts (90% normal / 10% exception).
        for ctx_id in 0..10 {
            let is_exc = ctx_id == 0;
            let ctx_name = format!("test_ctx_{ctx_id}");
            for _ in 0..6 {
                let (es, shared) = make_entities(&mut rng);
                let true_p_yes = match (is_exc, shared) {
                    (false, true) => 0.8,
                    (false, false) => 0.2,
                    (true, true) => 0.2,
                    (true, false) => 0.8,
                };
                let target = if rng.bernoulli(true_p_yes) { "[yes]" } else { "[no]" };
                pangine.reference_concept(&format!("{{t}} @~ [trial]-><{ctx_name}>-><{}>-><{}>->{{out}}", es[0], es[1])).unwrap();

                let out = pangine.reference_percept("out");
                let ctx_entity = pangine.reference_entity(&ctx_name);
                let view = pangine.answer_view(&out).unwrap();
                let raw: BTreeMap<String, f64> = view
                    .possibilities(&mut pangine)
                    .unwrap()
                    .into_iter()
                    .map(|p| (pangine.format_concept(p.value(), false), p.probability().as_f64()))
                    .collect();
                let kn: BTreeMap<String, f64> = view
                    .continuation_probabilities(&mut pangine, &ctx_entity)
                    .unwrap()
                    .into_iter()
                    .map(|(k, v)| (pangine.format_concept(&k, false), v.as_f64()))
                    .collect();

                raw_fresh_bits += smoothed_log_loss_bits(raw.get(target).copied().unwrap_or(0.0), 2);
                kn_fresh_bits += smoothed_log_loss_bits(kn.get(target).copied().unwrap_or(0.0), 2);
                fresh_queries += 1;
            }
        }

        // Regime 7B: Familiar exception contexts (`<exc_0>..<exc_2>`).
        for ctx_id in 0..3 {
            let ctx_name = format!("exc_{ctx_id}");
            for _ in 0..12 {
                let (es, shared) = make_entities(&mut rng);
                let true_p_yes = if shared { 0.2 } else { 0.8 };
                let target = if rng.bernoulli(true_p_yes) { "[yes]" } else { "[no]" };
                pangine.reference_concept(&format!("{{t}} @~ [trial]-><{ctx_name}>-><{}>-><{}>->{{out}}", es[0], es[1])).unwrap();

                let out = pangine.reference_percept("out");
                let ctx_entity = pangine.reference_entity(&ctx_name);
                let view = pangine.answer_view(&out).unwrap();
                let kn: BTreeMap<String, f64> = view
                    .continuation_probabilities(&mut pangine, &ctx_entity)
                    .unwrap()
                    .into_iter()
                    .map(|(k, v)| (pangine.format_concept(&k, false), v.as_f64()))
                    .collect();
                let top = kn.iter().max_by(|l, r| l.1.total_cmp(r.1)).map(|(k, _)| k.as_str());
                if top == Some(target) {
                    kn_fam_hits += 1;
                }
                fam_queries += 1;
            }
        }
    }

    let mean_raw = raw_fresh_bits / fresh_queries as f64;
    let mean_kn = kn_fresh_bits / fresh_queries as f64;
    let fam_acc = kn_fam_hits as f64 / fam_queries as f64;
    assert!(mean_kn < mean_raw - 0.10, "KN continuation must beat raw trial pooling on fresh contexts (raw={mean_raw:.3}, kn={mean_kn:.3})");
    assert!(fam_acc > 0.72, "KN continuation must preserve familiar exception contexts (acc={fam_acc:.3})");
}

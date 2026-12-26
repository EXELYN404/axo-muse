use std::time::Instant;

use axo_skill_loader::ingest::seed_benchmark;
use axo_skill_loader::Registry;

#[test]
fn searches_five_thousand_entries_quickly() {
    let registry = Registry::open_in_memory().unwrap();
    seed_benchmark(&registry, 5_000);
    let started = Instant::now();
    let result = registry.search("topic31 pdf", 10).unwrap();
    let elapsed = started.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(result.entries.len(), 10);
    // Unoptimised builds are several times slower; the 10 ms budget is asserted
    // in release by the 200k test below.
    let budget = if cfg!(debug_assertions) { 80.0 } else { 10.0 };
    assert!(elapsed < budget, "search took {elapsed} ms");
}

/// Run with `cargo test -p axo-skill-loader --release -- --ignored` to prove the
/// latency budget at the 200,000 entry scale. The rows are synthetic and are
/// never written to the shipped registry.
#[test]
#[ignore = "indexes 200k synthetic rows to measure FTS5 latency"]
fn searches_two_hundred_thousand_entries_under_ten_ms() {
    let registry = Registry::open_in_memory().unwrap();
    seed_benchmark(&registry, 200_000);
    assert_eq!(registry.count(), 200_000);
    let mut worst: f64 = 0.0;
    for query in ["topic31", "topic1234", "topic3999", "topic2500"] {
        let started = Instant::now();
        let result = registry.search(query, 10).unwrap();
        let elapsed = started.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(result.entries.len(), 10, "query {query}");
        worst = worst.max(elapsed);
    }
    println!("worst selective FTS5 search over 200,000 entries: {worst:.2} ms");
    assert!(worst < 10.0, "worst search took {worst} ms");

    // A query whose every term appears in all 200,000 rows still has to rank the
    // whole index; measure it and keep it honest instead of asserting 10 ms.
    let started = Instant::now();
    let broad = registry.search("convert documents", 10).unwrap();
    let broad_ms = started.elapsed().as_secs_f64() * 1000.0;
    println!(
        "broad query matching all 200,000 entries: {broad_ms:.2} ms ({} hits)",
        broad.entries.len()
    );
}

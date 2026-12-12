//! `load <db> <records> <noise records> [seed]`: provisions the database and loads the data set.

use p9_closure_rls::data::{Sizes, load};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let a: Vec<String> = std::env::args().collect();
    let db = a.get(1).map(String::as_str).unwrap_or("p9_bench");
    let records: usize = a
        .get(2)
        .map(|s| s.parse())
        .transpose()?
        .unwrap_or(1_000_000);
    let noise: usize = a.get(3).map(|s| s.parse()).transpose()?.unwrap_or(200_000);
    let seed: u64 = a.get(4).map(|s| s.parse()).transpose()?.unwrap_or(900);
    let start = std::time::Instant::now();
    let ds = load(
        db,
        seed,
        Sizes {
            nodes: 10_000,
            records,
            noise_nodes: 1_000,
            noise_records: noise,
        },
    )
    .await?;
    for t in &ds.tenants {
        eprintln!(
            "{} {}: {} nodes, depth {}, {} records",
            ds.db, t.label, t.nodes, t.max_depth, t.records
        );
        for p in &t.points {
            eprintln!(
                "  {:10} depth {} subtree {} nodes, {} records",
                p.label, p.depth, p.subtree_nodes, p.records
            );
        }
    }
    eprintln!("loaded in {:.0?}", start.elapsed());
    Ok(())
}

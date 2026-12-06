//! Cost of `Db::fork` (OpenSpec change `add-memory-fork`, task 6.5): fork time, the
//! longest commit a concurrent writer waited during the fork (the writer-lock
//! time) and time to first open of the fork, for a clone and for a full copy, idle
//! and under a write load, on SQLite and redb.
//!
//! cargo run --release -p tm-bench --example fork -- [--sizes 100000,10000000]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use tiramemsu::*;

fn v(s: impl std::fmt::Display) -> Value {
    Value::iri(format!("urn:tiramemsu:v:{s}"))
}

fn arg(name: &str) -> Option<String> {
    let a: Vec<String> = std::env::args().collect();
    a.iter()
        .position(|x| x == name)
        .and_then(|i| a.get(i + 1).cloned())
}

fn main() {
    let sizes: Vec<u64> = arg("--sizes")
        .unwrap_or_else(|| "100000,10000000".into())
        .split(',')
        .filter_map(|x| x.parse().ok())
        .collect();
    let dir = std::env::temp_dir().join(format!("tm-bench-fork-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    println!(
        "| backend | statements | file MB | copy | load | method | fork ms | writer wait ms (max commit) | first open ms |\n|---|---:|---:|---|---|---|---:|---:|---:|"
    );
    for backend in [Backend::Sqlite, Backend::Redb] {
        for &size in &sizes {
            let path = dir.join(format!("p-{size}.{}", backend.name()));
            let db = Arc::new(Db::create(&path, backend, OpenOptions::default()).expect("create"));
            for chunk in 0..size.div_ceil(100_000) {
                db.transact(TxOptions::default(), |t| {
                    for i in chunk * 100_000..((chunk + 1) * 100_000).min(size) {
                        t.assert(
                            v(format!("p{i}")),
                            v("role"),
                            v(format!("r{}", i % 50)),
                            Valid::ALWAYS,
                        )?;
                    }
                    Ok(())
                })
                .expect("load");
            }
            for (copy, cname) in [(CopyMode::Auto, "clone"), (CopyMode::Full, "full")] {
                for loaded in [false, true] {
                    let stop = Arc::new(AtomicBool::new(false));
                    let writer = loaded.then(|| {
                        let (db, stop) = (db.clone(), stop.clone());
                        std::thread::spawn(move || {
                            let mut worst = 0f64;
                            let mut n = 0u64;
                            while !stop.load(Ordering::Relaxed) {
                                n += 1;
                                let t = Instant::now();
                                let _ = db.transact(TxOptions::default(), |t| {
                                    t.assert(
                                        v(format!("w{n}")),
                                        v("role"),
                                        v("staff"),
                                        Valid::ALWAYS,
                                    )?;
                                    Ok(())
                                });
                                worst = worst.max(t.elapsed().as_secs_f64() * 1000.0);
                            }
                            worst
                        })
                    });
                    let dst = dir.join(format!("f-{size}-{cname}-{loaded}.{}", backend.name()));
                    let mb = std::fs::metadata(&path).map_or(0.0, |m| m.len() as f64 / 1e6);
                    let t = Instant::now();
                    let info = db
                        .fork(
                            &dst,
                            &ForkOptions {
                                copy,
                                ..ForkOptions::default()
                            },
                        )
                        .expect("fork");
                    let fork_ms = t.elapsed().as_secs_f64() * 1000.0;
                    stop.store(true, Ordering::Relaxed);
                    let wait = writer.map(|w| w.join().expect("writer"));
                    let t = Instant::now();
                    let child = Db::open(&dst, OpenOptions::default()).expect("open fork");
                    let _ = child.identity().expect("identity");
                    let open_ms = t.elapsed().as_secs_f64() * 1000.0;
                    println!(
                        "| {} | {size} | {mb:.0} | {cname} | {} | {:?} | {fork_ms:.1} | {} | {open_ms:.1} |",
                        backend.name(),
                        if loaded { "writes" } else { "idle" },
                        info.copy_method,
                        wait.map_or("-".into(), |w| format!("{w:.1}")),
                    );
                    drop(child);
                    let _ = std::fs::remove_file(&dst);
                }
            }
            drop(db);
            let _ = std::fs::remove_file(&path);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

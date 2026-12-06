//! Cost of `Db::merge_back` (OpenSpec change `add-memory-merge-back`, task 6.7):
//! preview time (including digest), apply time, and worst concurrent parent
//! writer wait time (writer-lock duration) for 10^4 and 10^5 child changes on
//! SQLite and redb.
//!
//! cargo run --release -p tm-bench --example merge_back -- [--sizes 10000,100000]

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
        .unwrap_or_else(|| "10000,100000".into())
        .split(',')
        .filter_map(|x| x.parse().ok())
        .collect();
    let dir = std::env::temp_dir().join(format!("tm-bench-merge-back-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    println!(
        "| backend | child changes | preview+digest ms | apply ms | writer wait ms (max commit) | undo ms |\n|---|---:|---:|---:|---:|---:|"
    );
    for backend in [Backend::Sqlite, Backend::Redb] {
        for &size in &sizes {
            let p_path = dir.join(format!("p-{size}.{}", backend.name()));
            let c_path = dir.join(format!("c-{size}.{}", backend.name()));
            let parent = Arc::new(
                Db::create(&p_path, backend, OpenOptions::default()).expect("create parent"),
            );
            // Seed a small base so parent isn't empty.
            parent
                .transact(TxOptions::default(), |tx| {
                    for i in 0..1000u64 {
                        tx.assert(v(format!("base{i}")), v("kind"), v("seed"), Valid::ALWAYS)?;
                    }
                    Ok(())
                })
                .expect("seed");
            let info = parent
                .fork(
                    &c_path,
                    &ForkOptions {
                        label: Some(format!("b{size}")),
                        ..ForkOptions::default()
                    },
                )
                .expect("fork");
            let child = Db::open(&c_path, OpenOptions::default()).expect("open child");
            for chunk in 0..size.div_ceil(50_000) {
                child
                    .transact(TxOptions::default(), |tx| {
                        for i in chunk * 50_000..((chunk + 1) * 50_000).min(size) {
                            tx.assert(
                                v(format!("e{i}")),
                                v("val"),
                                Value::Int(i as i64),
                                Valid::ALWAYS,
                            )?;
                        }
                        Ok(())
                    })
                    .expect("populate child");
            }

            let t = Instant::now();
            let prev = parent
                .preview_merge_back(&child, &MergeBackOptions::default())
                .expect("preview");
            let preview_ms = t.elapsed().as_secs_f64() * 1000.0;

            let stop = Arc::new(AtomicBool::new(false));
            let writer = {
                let (db, stop) = (parent.clone(), stop.clone());
                std::thread::spawn(move || {
                    let mut worst = 0f64;
                    let mut n = 0u64;
                    while !stop.load(Ordering::Relaxed) {
                        n += 1;
                        let wt = Instant::now();
                        let _ = db.transact(TxOptions::default(), |tx| {
                            tx.assert(
                                v(format!("w{n}")),
                                v("tick"),
                                Value::Int(n as i64),
                                Valid::ALWAYS,
                            )?;
                            Ok(())
                        });
                        worst = worst.max(wt.elapsed().as_secs_f64() * 1000.0);
                    }
                    worst
                })
            };

            let t = Instant::now();
            let rep = parent
                .merge_back(
                    &child,
                    &MergeBackOptions {
                        expect: Some(prev.digest),
                        ..MergeBackOptions::default()
                    },
                )
                .expect("apply");
            let apply_ms = t.elapsed().as_secs_f64() * 1000.0;
            stop.store(true, Ordering::Relaxed);
            let writer_wait_ms = writer.join().expect("writer");

            let t = Instant::now();
            let _undo = parent
                .undo_merge_back(&info.uuid, rep.merge_t.expect("merge_t"))
                .expect("undo");
            let undo_ms = t.elapsed().as_secs_f64() * 1000.0;

            println!(
                "| {} | {size} | {preview_ms:.1} | {apply_ms:.1} | {writer_wait_ms:.1} | {undo_ms:.1} |",
                backend.name(),
            );
            drop(child);
            drop(parent);
            let _ = std::fs::remove_file(&c_path);
            let _ = std::fs::remove_file(&p_path);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

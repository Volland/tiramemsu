//! Throwaway measurements behind `docs/performance-review.md` (2026-12-05).
//!
//! cargo run --release -- 300000 ./data            # the full pass: load, reads, writes on both engines
//! cargo run --release -- 300000 ./data <mode> [s] # one phase on the files of the full pass
//!
//! Modes: read-sqlite-plain | read-sqlite-qpsg | read-sqlite-mmap | read-sqlite-qpsg-mmap,
//! wsqlite[-temp][-cache][-wal] (fresh file, load then commits), and the loops that
//! were sampled with `sample <pid>`: load-sqlite, load-redb, commit-sqlite, commit-redb,
//! read-sqlite-st, read-sqlite-mt, read-redb-st, read-redb-mt, spin-qpsg.
//! Pragmas are set through the host's registration hook, so the engine is unchanged.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use tiramemsu::*;
use tm_bench::gen::{self, O};

const PREFIX: &str = "PREFIX wd: <urn:wd:> ";

fn iri(s: &str) -> Value {
    Value::iri(format!("urn:wd:{s}"))
}
fn object(o: &O) -> Value {
    match o {
        O::Iri(s) => iri(s),
        O::Int(i) => Value::Int(*i),
        O::Str(s) => Value::str(s.clone()),
    }
}

fn load(db: &Db, data: &[gen::Triple]) -> (f64, f64) {
    let t = Instant::now();
    let mut s = db.bulk_import().unwrap();
    for part in data.chunks(50_000) {
        s.chunk(|tx| {
            for t in part {
                tx.assert(iri(&t.s), Value::iri(gen::predicate_iri(&t.p)), object(&t.o), Valid::ALWAYS)?;
            }
            Ok(())
        })
        .unwrap();
    }
    let chunks = t.elapsed().as_secs_f64();
    let t2 = Instant::now();
    s.finish();
    (chunks, t2.elapsed().as_secs_f64())
}

fn per_us(n: usize, f: impl Fn(usize)) -> f64 {
    for i in 0..n.min(2000) {
        f(i);
    }
    let t = Instant::now();
    for i in 0..n {
        f(i);
    }
    t.elapsed().as_secs_f64() * 1e6 / n as f64
}

fn reads(name: &str, db: &Arc<Db>, users: usize) {
    let trivial = per_us(20_000, |_| {
        db.now().sparql("SELECT ?x WHERE { VALUES ?x { 1 } }").unwrap();
    });
    let same = per_us(20_000, |_| {
        db.now()
            .sparql(&format!("{PREFIX}SELECT ?p ?o WHERE {{ wd:user7 ?p ?o }}"))
            .unwrap();
    });
    let point = per_us(20_000, |i| {
        let u = (i * 7919) % users;
        db.now()
            .sparql(&format!("{PREFIX}SELECT ?p ?o WHERE {{ wd:user{u} ?p ?o }}"))
            .unwrap();
    });
    let hop = per_us(20_000, |i| {
        let u = (i * 7919) % users;
        db.now()
            .sparql(&format!(
                "{PREFIX}SELECT ?f ?p WHERE {{ wd:user{u} wd:follows ?f . ?f wd:likes ?p }}"
            ))
            .unwrap();
    });
    println!("{name}: trivial query {trivial:.1} us | same point {same:.1} us | point (random user) {point:.1} us | 2-hop (random user) {hop:.1} us");
    for threads in [1usize, 2, 4, 8] {
        let per = 20_000;
        let t = Instant::now();
        std::thread::scope(|sc| {
            for k in 0..threads {
                let db = db.clone();
                sc.spawn(move || {
                    for i in 0..per {
                        let u = ((k * per + i) * 7919) % users;
                        db.now()
                            .sparql(&format!(
                                "{PREFIX}SELECT ?f ?p WHERE {{ wd:user{u} wd:follows ?f . ?f wd:likes ?p }}"
                            ))
                            .unwrap();
                    }
                });
            }
        });
        let qps = (threads * per) as f64 / t.elapsed().as_secs_f64();
        println!("{name}: 2-hop, {threads} threads: {qps:.0} q/s");
    }
}

fn writes(name: &str, db: &Db) {
    let n = 5000;
    let mut lat: Vec<f64> = Vec::with_capacity(n);
    for i in 0..n {
        let t = Instant::now();
        db.transact(TxOptions::default(), |tx| {
            tx.assert(iri(&format!("probe{i}")), iri("name"), Value::str(format!("Probe {i}")), Valid::ALWAYS)?;
            Ok(())
        })
        .unwrap();
        lat.push(t.elapsed().as_secs_f64() * 1e6);
    }
    let mean = lat.iter().sum::<f64>() / n as f64;
    lat.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
        "{name}: single-statement commit: mean {mean:.0} us, p50 {:.0}, p99 {:.0}, max {:.0} us",
        lat[n / 2],
        lat[n * 99 / 100],
        lat[n - 1]
    );
    // the same 5000 statements as transactions of 100
    let t = Instant::now();
    for c in 0..50 {
        db.transact(TxOptions::default(), |tx| {
            for i in 0..100 {
                let k = c * 100 + i;
                tx.assert(iri(&format!("batch{k}")), iri("name"), Value::str(format!("Batch {k}")), Valid::ALWAYS)?;
            }
            Ok(())
        })
        .unwrap();
    }
    println!("{name}: 100-statement commits: {:.1} us per statement", t.elapsed().as_secs_f64() * 1e6 / 5000.0);
}

fn sqlite(dir: &Path, name: &str, pragmas: &'static [&'static str], data: &[gen::Triple], users: usize) {
    let path = dir.join(format!("{name}.db"));
    let host = RusqliteHost::new().with_register(Arc::new(move |c: &rusqlite::Connection| {
        for p in pragmas {
            let mut st = c.prepare(p)?;
            let mut rows = st.query([])?;
            while rows.next()?.is_some() {}
        }
        Ok(())
    }));
    let opts = OpenOptions { readers: 8, ..OpenOptions::default() };
    let db = Arc::new(Db::open_with_host(host, &path, opts).unwrap());
    let (chunks, finish) = load(&db, data);
    println!(
        "{name}: load {:.1} s ({:.1} us per statement) + finish/ANALYZE {:.2} s, file {:.0} MB",
        chunks,
        chunks * 1e6 / data.len() as f64,
        finish,
        std::fs::metadata(&path).unwrap().len() as f64 / 1e6
    );
    let t = Instant::now();
    db.optimize().unwrap();
    println!("{name}: full ANALYZE again: {:.2} s", t.elapsed().as_secs_f64());
    reads(name, &db, users);
    writes(name, &db);
}


fn spin_reads(db: &Arc<Db>, users: usize, threads: usize, secs: u64, two_hop: bool) {
    let until = Instant::now() + std::time::Duration::from_secs(secs);
    let total = std::sync::atomic::AtomicU64::new(0);
    std::thread::scope(|sc| {
        for k in 0..threads {
            let db = db.clone();
            let total = &total;
            sc.spawn(move || {
                let mut i = 0usize;
                while Instant::now() < until {
                    for _ in 0..200 {
                        let u = ((k * 1_000_003 + i) * 7919) % users;
                        let q = if two_hop {
                            format!("{PREFIX}SELECT ?f ?p WHERE {{ wd:user{u} wd:follows ?f . ?f wd:likes ?p }}")
                        } else {
                            format!("{PREFIX}SELECT ?p ?o WHERE {{ wd:user{u} ?p ?o }}")
                        };
                        db.now().sparql(&q).unwrap();
                        i += 1;
                    }
                    total.fetch_add(200, std::sync::atomic::Ordering::Relaxed);
                }
            });
        }
    });
    println!("{threads} threads: {:.0} q/s", total.into_inner() as f64 / secs as f64);
}

fn spin_commits(db: &Db, secs: u64, tag: &str) {
    let until = Instant::now() + std::time::Duration::from_secs(secs);
    let mut i = 0u64;
    while Instant::now() < until {
        db.transact(TxOptions::default(), |tx| {
            tx.assert(iri(&format!("{tag}{i}")), iri("name"), Value::str(format!("Spin {i}")), Valid::ALWAYS)?;
            Ok(())
        })
        .unwrap();
        i += 1;
    }
    println!("{i} commits in {secs} s: {:.0} us each", secs as f64 * 1e6 / i as f64);
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let scale: u64 = a.get(1).and_then(|s| s.parse().ok()).unwrap_or(300_000);
    let dir = std::path::PathBuf::from(a.get(2).cloned().unwrap_or_else(|| "data".into()));
    let mode = a.get(3).cloned().unwrap_or_else(|| "all".into());
    let secs: u64 = a.get(4).and_then(|s| s.parse().ok()).unwrap_or(12);
    let data = gen::watdiv(scale, 7);
    let users = data.iter().filter(|t| t.p == "follows").map(|t| t.s.clone()).collect::<std::collections::HashSet<_>>().len();
    if mode != "all" {
        println!("pid {}", std::process::id());
        let big = OpenOptions { readers: 8, optimize_every: u64::MAX, ..OpenOptions::default() };
        match mode.as_str() {
            "load-sqlite" => {
                let p = dir.join("load-probe.db");
                let _ = std::fs::remove_file(&p);
                let db = Db::open(&p, big).unwrap();
                let (c, _) = load(&db, &data);
                println!("load {c:.1} s");
            }
            "load-redb" => {
                let p = dir.join("load-probe.redb");
                let _ = std::fs::remove_file(&p);
                let db = Db::create(&p, Backend::Redb, OpenOptions::default()).unwrap();
                let (c, _) = load(&db, &data);
                println!("load {c:.1} s");
            }
            "read-sqlite-mt" => spin_reads(&Arc::new(Db::open(dir.join("sqlite-default.db"), big).unwrap()), users, 8, secs, true),
            "read-sqlite-st" => spin_reads(&Arc::new(Db::open(dir.join("sqlite-default.db"), big).unwrap()), users, 1, secs, false),
            "read-redb-mt" => spin_reads(&Arc::new(Db::open(dir.join("redb.db"), OpenOptions::default()).unwrap()), users, 8, secs, true),
            "read-redb-st" => spin_reads(&Arc::new(Db::open(dir.join("redb.db"), OpenOptions::default()).unwrap()), users, 1, secs, false),
            "commit-sqlite" => spin_commits(&Db::open(dir.join("sqlite-default.db"), big).unwrap(), secs, &format!("s{}", std::process::id())),
            "commit-redb" => spin_commits(&Db::open(dir.join("redb.db"), OpenOptions::default()).unwrap(), secs, &format!("s{}", std::process::id())),
            "read-sqlite-qpsg" | "read-sqlite-plain" | "read-sqlite-qpsg-mmap" | "read-sqlite-mmap" => {
                let qpsg = mode.contains("qpsg");
                let mmap = mode.contains("mmap");
                let host = RusqliteHost::new().with_register(Arc::new(move |c: &rusqlite::Connection| {
                    if qpsg {
                        c.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true)?;
                    }
                    if mmap {
                        let mut st = c.prepare("PRAGMA mmap_size = 2147483648")?;
                        let mut rows = st.query([])?;
                        while rows.next()?.is_some() {}
                    }
                    Ok(())
                }));
                let db = Arc::new(Db::open_with_host(host, dir.join("sqlite-default.db"), big).unwrap());
                reads(&mode, &db, users);
            }
            "spin-qpsg" => {
                let host = RusqliteHost::new().with_register(Arc::new(move |c: &rusqlite::Connection| {
                    c.set_db_config(rusqlite::config::DbConfig::SQLITE_DBCONFIG_ENABLE_QPSG, true)?;
                    Ok(())
                }));
                let db = Arc::new(Db::open_with_host(host, dir.join("sqlite-default.db"), big).unwrap());
                spin_reads(&db, users, 8, secs, true);
            }
            m if m.starts_with("wsqlite") => {
                // wsqlite[-temp][-cache][-wal]: writes on SQLite with extra pragmas
                let temp = m.contains("-temp");
                let cache = m.contains("-cache");
                let wal = m.contains("-wal");
                let host = RusqliteHost::new().with_register(Arc::new(move |c: &rusqlite::Connection| {
                    let mut run = |sql: &str| -> rusqlite::Result<()> {
                        let mut st = c.prepare(sql)?;
                        let mut rows = st.query([])?;
                        while rows.next()?.is_some() {}
                        Ok(())
                    };
                    if temp { run("PRAGMA temp_store = MEMORY")?; }
                    if cache { run("PRAGMA cache_size = -262144")?; }
                    if wal { run("PRAGMA wal_autocheckpoint = 20000")?; }
                    Ok(())
                }));
                let p = dir.join(format!("{m}.db"));
                for ext in ["", "-wal", "-shm"] { let _ = std::fs::remove_file(format!("{}{ext}", p.display())); }
                let db = Db::open_with_host(host, &p, OpenOptions { readers: 2, optimize_every: u64::MAX, ..OpenOptions::default() }).unwrap();
                let (c, f) = load(&db, &data);
                println!("{m}: load {c:.1} s ({:.1} us per statement), finish {f:.2} s", c * 1e6 / data.len() as f64);
                writes(m, &db);
            }
            other => panic!("unknown mode {other}"),
        }
        return;
    }
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    println!("{} statements, {users} users with follows", data.len());


    sqlite(&dir, "sqlite-default", &[], &data, users);
    sqlite(
        &dir,
        "sqlite-tuned",
        &["PRAGMA cache_size = -262144", "PRAGMA mmap_size = 2147483648"],
        &data,
        users,
    );

    let path = dir.join("redb.db");
    let db = Arc::new(Db::create(&path, Backend::Redb, OpenOptions::default()).unwrap());
    let (chunks, finish) = load(&db, &data);
    println!(
        "redb: load {:.1} s ({:.1} us per statement) + finish {:.2} s, file {:.0} MB",
        chunks,
        chunks * 1e6 / data.len() as f64,
        finish,
        std::fs::metadata(&path).unwrap().len() as f64 / 1e6
    );
    // what opening one snapshot costs, with nothing read from it
    let store = db.redb_store().unwrap().clone();
    let open = per_us(200_000, |_| {
        let r = tm_store::Backend::read(&*store).unwrap();
        std::hint::black_box(&r);
    });
    println!("redb: open one read snapshot (all tables): {open:.2} us");
    reads("redb", &db, users);
    writes("redb", &db);
}

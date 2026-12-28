//! `tm lease claim|release|list|prune` and `tm volatile set|clear|get` (OpenSpec
//! change `add-volatile-surfaces`).
//!
//! Subjects, keys and holders are IRIs. Lease instants are epoch milliseconds or
//! RFC 3339 dates and date-times; `--at` defaults to this machine's clock. The core
//! never reads a clock to judge a lease: the command line supplies one for a person
//! at a shell, and prints the instant it used.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::Subcommand;
use serde_json::json;
use tiramemsu::value::{parse_date, parse_datetime};
use tiramemsu::*;

/// The exit status of a claim another holder still has: neither success nor an error.
pub const HELD_STATUS: u8 = 3;

static HELD: AtomicBool = AtomicBool::new(false);

/// True when the command that ran was a claim that found the lease held.
pub fn held() -> bool {
    HELD.load(Ordering::Relaxed)
}

/// `tm lease`: exclusive, expiring claims on `(subject, key)`.
#[derive(Subcommand)]
pub enum LeaseCmd {
    /// Claim (or renew) the lease on SUBJECT KEY for HOLDER. Exits 3, writing nothing,
    /// when another holder's lease is live.
    Claim {
        file: PathBuf,
        subject: String,
        key: String,
        holder: String,
        /// When the lease expires (exclusive): an instant.
        #[arg(long, conflicts_with = "ttl", required_unless_present = "ttl")]
        until: Option<String>,
        /// How long the lease lasts from `--at`: `30s`, `5m`, `2h`, `1d` or milliseconds.
        #[arg(long)]
        ttl: Option<String>,
        /// The claim instant (default: now, on this machine's clock).
        #[arg(long)]
        at: Option<String>,
        /// Treat a held lease as an error (exit 1) instead of exit 3.
        #[arg(long)]
        require: bool,
        /// Print JSON instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Release HOLDER's own lease on SUBJECT KEY, live or expired.
    Release {
        file: PathBuf,
        subject: String,
        key: String,
        holder: String,
        /// Print JSON instead of text.
        #[arg(long)]
        json: bool,
    },
    /// List the leases live at an instant.
    List {
        file: PathBuf,
        /// The instant (default: now).
        #[arg(long)]
        at: Option<String>,
        /// Print JSON instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Delete every lease not live at an instant.
    Prune {
        file: PathBuf,
        /// The instant (default: now).
        #[arg(long)]
        at: Option<String>,
        /// Print JSON instead of text.
        #[arg(long)]
        json: bool,
    },
}

/// `tm volatile`: high-churn values beside the graph, with no history.
#[derive(Subcommand)]
pub enum VolatileCmd {
    /// Set the volatile value of SUBJECT KEY. VALUE is a number, `true`/`false`, an
    /// IRI in angle brackets (`<urn:x>`) or else a string.
    Set {
        file: PathBuf,
        subject: String,
        key: String,
        value: String,
    },
    /// Remove the volatile value of SUBJECT KEY.
    Clear {
        file: PathBuf,
        subject: String,
        key: String,
    },
    /// Print the value of SUBJECT KEY in the present: a statement's object, else the
    /// volatile value.
    Get {
        file: PathBuf,
        subject: String,
        key: String,
        /// Print JSON instead of text.
        #[arg(long)]
        json: bool,
    },
}

fn usage(msg: impl Into<String>) -> Error {
    Error::invalid_query(msg)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// An instant: epoch milliseconds, or an RFC 3339 date or date-time.
fn instant(s: &str) -> Result<i64> {
    let s = s.trim();
    if let Ok(ms) = s.parse::<i64>() {
        return Ok(ms);
    }
    parse_datetime(s)
        .map(|(ms, _)| ms)
        .or_else(|| parse_date(s).map(|d| d * 86_400_000))
        .ok_or_else(|| {
            usage(format!(
                "{s:?} is not an instant (epoch milliseconds or an RFC 3339 date or date-time)"
            ))
        })
}

fn at_or_now(at: Option<&str>) -> Result<i64> {
    at.map_or_else(|| Ok(now_ms()), instant)
}

/// A duration: `30s`, `5m`, `2h`, `1d`, `250ms` or plain milliseconds.
fn duration_ms(s: &str) -> Result<i64> {
    let s = s.trim();
    let (num, unit) = match s.find(|c: char| !c.is_ascii_digit()) {
        Some(i) => s.split_at(i),
        None => (s, "ms"),
    };
    let n: i64 = num
        .parse()
        .map_err(|_| usage(format!("{s:?} is not a duration (e.g. 30s, 5m, 2h, 1d)")))?;
    let scale = match unit {
        "ms" => 1,
        "s" => 1_000,
        "m" => 60_000,
        "h" => 3_600_000,
        "d" => 86_400_000,
        _ => {
            return Err(usage(format!(
                "{s:?}: unknown unit {unit:?} (ms, s, m, h, d)"
            )))
        }
    };
    n.checked_mul(scale)
        .ok_or_else(|| usage(format!("{s:?} is too long")))
}

/// A volatile value from the command line.
fn value(s: &str) -> Value {
    if let Some(iri) = s.strip_prefix('<').and_then(|r| r.strip_suffix('>')) {
        return Value::iri(iri.to_string());
    }
    match s {
        "true" => return Value::Bool(true),
        "false" => return Value::Bool(false),
        _ => {}
    }
    if let Ok(i) = s.parse::<i64>() {
        return Value::Int(i);
    }
    if let Ok(f) = s.parse::<f64>() {
        return Value::Double(f);
    }
    Value::str(s)
}

fn lease_json(view: &View<'_>, l: &Lease) -> Result<serde_json::Value> {
    Ok(json!({
        "holder": tiramemsu_json::value_to_json(&view.decode(l.holder)?),
        "claimedAt": l.claimed_at,
        "expiresAt": l.expires_at,
    }))
}

/// Runs `tm lease`.
// @tg: implements:: [[openspec:volatile-state#The tm CLI manages leases and volatile values]]
pub fn lease(cmd: LeaseCmd, open: impl Fn(&std::path::Path) -> Result<Db>) -> Result<()> {
    match cmd {
        LeaseCmd::Claim {
            file,
            subject,
            key,
            holder,
            until,
            ttl,
            at,
            require,
            json,
        } => {
            let db = open(&file)?;
            let at = at_or_now(at.as_deref())?;
            let until = match (until, ttl) {
                (Some(u), _) => instant(&u)?,
                (None, Some(t)) => at.saturating_add(duration_ms(&t)?),
                (None, None) => return Err(usage("give --until or --ttl")),
            };
            let (s, k, h) = (Value::iri(subject), Value::iri(key), Value::iri(holder));
            // a held claim aborts its transaction, so polling a busy lease leaves no
            // transaction or term behind
            let done = db.transact(TxOptions::default(), |tx| {
                match tx.claim_lease(s.clone(), k.clone(), h.clone(), at, until)? {
                    LeaseClaim::Granted(_) => Ok(()),
                    LeaseClaim::Held(l) => Err(Error::LeaseHeld {
                        holder: tx.decode(l.holder)?,
                        claimed_at: l.claimed_at,
                        expires_at: l.expires_at,
                    }),
                }
            });
            let view = db.now();
            match done {
                Ok(_) => {
                    let l = view
                        .lease(
                            view.encode(&s)?.expect("claimed"),
                            view.encode(&k)?.expect("claimed"),
                            at,
                        )?
                        .expect("the granted lease is live at its claim instant");
                    if json {
                        println!(
                            "{}",
                            json!({ "granted": true, "at": at, "lease": lease_json(&view, &l)? })
                        );
                    } else {
                        println!("granted until {} (claimed at {at})", l.expires_at);
                    }
                }
                Err(e @ Error::LeaseHeld { .. }) if require => return Err(e),
                Err(Error::LeaseHeld {
                    holder,
                    claimed_at,
                    expires_at,
                }) => {
                    if json {
                        println!(
                            "{}",
                            json!({ "granted": false, "at": at, "lease": {
                                "holder": tiramemsu_json::value_to_json(&holder),
                                "claimedAt": claimed_at, "expiresAt": expires_at } })
                        );
                    } else {
                        println!("held by {holder} until {expires_at}");
                    }
                    HELD.store(true, Ordering::Relaxed);
                }
                Err(e) => return Err(e),
            }
            Ok(())
        }
        LeaseCmd::Release {
            file,
            subject,
            key,
            holder,
            json,
        } => {
            let db = open(&file)?;
            let (s, k, h) = (Value::iri(subject), Value::iri(key), Value::iri(holder));
            let mut released = false;
            db.transact(TxOptions::default(), |tx| {
                released = tx.release_lease(s.clone(), k.clone(), h.clone())?;
                Ok(())
            })?;
            if json {
                println!("{}", json!({ "released": released }));
            } else {
                println!(
                    "{}",
                    if released {
                        "released"
                    } else {
                        "no lease of this holder"
                    }
                );
            }
            Ok(())
        }
        LeaseCmd::List { file, at, json } => {
            let db = open(&file)?;
            let at = at_or_now(at.as_deref())?;
            let view = db.now();
            let leases = view.leases(at)?;
            if json {
                let rows = leases
                    .iter()
                    .map(|(s, k, l)| {
                        let mut j = lease_json(&view, l)?;
                        j["s"] = tiramemsu_json::value_to_json(&view.decode(*s)?);
                        j["key"] = tiramemsu_json::value_to_json(&view.decode(*k)?);
                        Ok(j)
                    })
                    .collect::<Result<Vec<_>>>()?;
                println!("{}", json!({ "at": at, "leases": rows }));
            } else {
                for (s, k, l) in &leases {
                    println!(
                        "{} {} held by {} until {}",
                        view.decode(*s)?,
                        view.decode(*k)?,
                        view.decode(l.holder)?,
                        l.expires_at
                    );
                }
                println!("{} live at {at}", leases.len());
            }
            Ok(())
        }
        LeaseCmd::Prune { file, at, json } => {
            let db = open(&file)?;
            let at = at_or_now(at.as_deref())?;
            let mut pruned = 0;
            db.transact(TxOptions::default(), |tx| {
                pruned = tx.prune_leases(at)?;
                Ok(())
            })?;
            if json {
                println!("{}", json!({ "pruned": pruned, "at": at }));
            } else {
                println!("pruned {pruned} lease(s) not live at {at}");
            }
            Ok(())
        }
    }
}

/// Runs `tm volatile`.
// @tg: implements:: [[openspec:volatile-state#The tm CLI manages leases and volatile values]]
pub fn volatile(cmd: VolatileCmd, open: impl Fn(&std::path::Path) -> Result<Db>) -> Result<()> {
    match cmd {
        VolatileCmd::Set {
            file,
            subject,
            key,
            value: v,
        } => {
            let db = open(&file)?;
            let (s, k, v) = (Value::iri(subject), Value::iri(key), value(&v));
            db.transact(TxOptions::default(), |tx| {
                tx.set_volatile(s.clone(), k.clone(), v.clone())
            })?;
            Ok(())
        }
        VolatileCmd::Clear { file, subject, key } => {
            let db = open(&file)?;
            let (s, k) = (Value::iri(subject), Value::iri(key));
            db.transact(TxOptions::default(), |tx| {
                tx.clear_volatile(s.clone(), k.clone())
            })?;
            Ok(())
        }
        VolatileCmd::Get {
            file,
            subject,
            key,
            json,
        } => {
            let db = open(&file)?;
            let view = db.now();
            let (s, k) = (
                view.encode(&Value::iri(subject))?,
                view.encode(&Value::iri(key))?,
            );
            let values = match (s, k) {
                (Some(s), Some(k)) => view
                    .values(s, k)?
                    .into_iter()
                    .map(|o| view.decode(o))
                    .collect::<Result<Vec<_>>>()?,
                _ => vec![],
            };
            if json {
                let vs: Vec<_> = values.iter().map(tiramemsu_json::value_to_json).collect();
                println!("{}", json!(vs));
            } else {
                for v in &values {
                    println!("{v}");
                }
            }
            Ok(())
        }
    }
}

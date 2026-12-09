//! How long the native engine takes to render a piece, with development
//! instances resting and not, alternated in one session:
//!
//! ```text
//! cargo run --release --example engine_timing -- <document.json>
//!     [--seconds S] [--from S] [--runs N] [--block FRAMES] [--rate HZ] [--block-at S]
//!     [--retiring on|off] [--retire-threshold DB]
//! ```
//!
//! Each run loads the piece afresh, renders `--from` seconds untimed, then
//! times `--seconds` more block by block (`--block` frames, 128 as the
//! browser's render quantum). It prints one JSON line per run:
//!
//! ```text
//! {"resting": bool, "run": n, "share": render time / audio time,
//!  "slowest_block_ms": f, "block_at_ms": f | null}
//! ```
//!
//! `block_at_ms` is the time of the block holding second `--block-at` of
//! the piece (counted from its start), when asked. Instances retire
//! inaudible tails as the engine does by default (80 dB under their peak)
//! unless `--retiring off` or `--retire-threshold` says otherwise; resting
//! off means retiring off too. A last line gives the
//! medians per mode: `{"summary": {"on": {...}, "off": {...}}}`. Package
//! refs resolve from the package cache (`FUGUE_PACKS_DIR`, else
//! `~/.fugue/packs`).
//!
//! The worst wake measured, 192 voices woken by one gate (see the warm-up
//! budget in `src/invention/development/rest/budget.rs`), is the block
//! holding second 3.999 of `tests/fixtures/resting/shared_gate.json`:
//!
//! ```text
//! cargo run --release --example engine_timing -- \
//!     tests/fixtures/resting/shared_gate.json --seconds 6 --runs 15 --block-at 3.999
//! ```

use std::error::Error;
use std::time::Instant;

use fugue::RenderEngine;
use serde_json::{json, Value};

struct Options {
    piece: String,
    seconds: f64,
    from: f64,
    runs: usize,
    block: usize,
    rate: u32,
    block_at: Option<f64>,
    retiring: bool,
    retire_threshold: Option<f32>,
}

const USAGE: &str = "usage: engine_timing <document.json> [--seconds S] [--from S] \
                     [--runs N] [--block FRAMES] [--rate HZ] [--block-at S] \
                     [--retiring on|off] [--retire-threshold DB]";

fn options() -> Result<Options, String> {
    let mut args = std::env::args().skip(1);
    let mut options = Options {
        piece: String::new(),
        seconds: 30.0,
        from: 0.0,
        runs: 5,
        block: 128,
        rate: 48_000,
        block_at: None,
        retiring: true,
        retire_threshold: None,
    };
    while let Some(arg) = args.next() {
        let mut value = |name: &str| {
            args.next()
                .ok_or_else(|| format!("{name} needs a value\n{USAGE}"))
        };
        let number = |text: String| {
            text.parse::<f64>()
                .ok()
                .filter(|n| n.is_finite() && *n >= 0.0)
                .ok_or_else(|| format!("{text} is not a number\n{USAGE}"))
        };
        match arg.as_str() {
            "--seconds" => options.seconds = number(value("--seconds")?)?,
            "--from" => options.from = number(value("--from")?)?,
            "--runs" => options.runs = number(value("--runs")?)? as usize,
            "--block" => options.block = number(value("--block")?)? as usize,
            "--rate" => options.rate = number(value("--rate")?)? as u32,
            "--block-at" => options.block_at = Some(number(value("--block-at")?)?),
            "--retiring" => {
                options.retiring = match value("--retiring")?.as_str() {
                    "on" => true,
                    "off" => false,
                    other => return Err(format!("--retiring is on or off, not {other}\n{USAGE}")),
                }
            }
            "--retire-threshold" => {
                options.retire_threshold = Some(number(value("--retire-threshold")?)? as f32)
            }
            "-h" | "--help" => return Err(USAGE.to_string()),
            _ if arg.starts_with("--") => return Err(format!("unknown option {arg}\n{USAGE}")),
            _ if options.piece.is_empty() => options.piece = arg,
            _ => return Err(format!("one document at a time\n{USAGE}")),
        }
    }
    if options.piece.is_empty() || options.runs == 0 || options.block == 0 || options.rate == 0 {
        return Err(USAGE.to_string());
    }
    Ok(options)
}

/// One timed render.
struct Run {
    share: f64,
    slowest_ms: f64,
    block_at_ms: Option<f64>,
}

fn run(json: &str, options: &Options, resting: bool) -> Result<Run, Box<dyn Error>> {
    let mut engine = RenderEngine::new(options.rate);
    engine.set_resting(resting);
    engine.set_retiring(options.retiring);
    if let Some(decibels) = options.retire_threshold {
        engine.set_retire_threshold(decibels);
    }
    engine.load_json(json)?;
    engine.set_block_size(options.block);
    let mut buffer = vec![0.0f32; options.block * 2];
    let rate = f64::from(options.rate);
    let blocks = |seconds: f64| (seconds * rate / options.block as f64).round() as usize;
    let untimed = blocks(options.from);
    for _ in 0..untimed {
        engine.render_interleaved(&mut buffer)?;
    }
    let at = options
        .block_at
        .map(|seconds| (seconds * rate) as usize / options.block);
    let (mut total, mut slowest, mut block_at_ms) = (0.0, 0.0f64, None);
    for k in untimed..untimed + blocks(options.seconds) {
        let start = Instant::now();
        engine.render_interleaved(&mut buffer)?;
        let ms = start.elapsed().as_secs_f64() * 1000.0;
        total += ms;
        slowest = slowest.max(ms);
        if at == Some(k) {
            block_at_ms = Some(ms);
        }
    }
    let audio_ms = blocks(options.seconds) as f64 * options.block as f64 / rate * 1000.0;
    Ok(Run {
        share: total / audio_ms,
        slowest_ms: slowest,
        block_at_ms,
    })
}

fn median(mut values: Vec<f64>) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f64::total_cmp);
    let n = values.len();
    Some(if n % 2 == 1 {
        values[n / 2]
    } else {
        (values[n / 2 - 1] + values[n / 2]) / 2.0
    })
}

fn summary(runs: &[Run]) -> Value {
    json!({
        "share": median(runs.iter().map(|r| r.share).collect()),
        "slowest_block_ms": median(runs.iter().map(|r| r.slowest_ms).collect()),
        "block_at_ms": median(runs.iter().filter_map(|r| r.block_at_ms).collect()),
    })
}

fn main() -> Result<(), Box<dyn Error>> {
    let options = match options() {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    let json = std::fs::read_to_string(&options.piece)?;
    let (mut on, mut off) = (Vec::new(), Vec::new());
    for n in 0..options.runs {
        // Alternate which goes first, so drift in the machine's load falls
        // on both alike.
        let order = if n % 2 == 0 {
            [true, false]
        } else {
            [false, true]
        };
        for resting in order {
            let timed = run(&json, &options, resting)?;
            println!(
                "{}",
                json!({
                    "resting": resting,
                    "run": n,
                    "share": timed.share,
                    "slowest_block_ms": timed.slowest_ms,
                    "block_at_ms": timed.block_at_ms,
                })
            );
            if resting { &mut on } else { &mut off }.push(timed);
        }
    }
    println!(
        "{}",
        json!({ "summary": { "on": summary(&on), "off": summary(&off) } })
    );
    Ok(())
}

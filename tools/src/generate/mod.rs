//! `sdm gen`: deterministic, streaming synthetic data. See CONTRACT.md.
mod args;
mod data;
mod rng;
mod sink;
mod stream;
mod tables;

use args::Args;
use sink::{Format, Sink};
use std::io::Write;

#[allow(unused_imports)]
pub(crate) use args::{parse_count, parse_duration_ms};

const HELP: &str = "usage: sdm gen <users|products|orders|order-items|events|keys|urls|metrics|messages|graph|trace|tree> [flags]
common: --count N (5m, 10k) --seed S (42) --format csv|ndjson|sql|tsv (csv) --out PATH (- = stdout)
        --header/--no-header --table NAME (sql) --start-id N (1)
users:       --country-skew zipf:S|uniform (zipf:1.1) --since 2020-01-01 --until 2026-01-01
products:    --categories 50
orders:      --users N --user-skew zipf:S|uniform (zipf:1.1) --since --until
order-items: --orders N --products M --items-per-order mean:3 --product-skew zipf:S|uniform (zipf:1.1)
events:      --rate-per-sec R --burst at=10m,len=30s,x=20 --users N --start TS
keys:        --keyspace K --dist zipf:S|uniform|latest|hotset:F:P --read-ratio 0.95 --rate-per-sec
urls:        --dup-rate 0.1 --users N   (code = unique base62, length 7)
metrics:     --hosts H --metrics M --interval 10s --anomaly host=h3,at=2h,len=10m,kind=spike|drop|stuck
messages:    --rooms R --users U --room-skew zipf:S --rate-per-sec
graph:       --users N --avg-follows F --followee-skew zipf:S (rows = edges; --count ignored)
tree:        --nodes N --fanout F (3)  columns id,parent_id,name,depth (root parent NULL)
trace:       --kind shortener|feed|catalog|chat|payments --rate-per-sec R --duration D --keyspace K
Output is byte-identical for the same flags and --seed. Zipf uses rejection-inversion (O(1) memory).";

pub fn run(argv: Vec<String>) -> Result<(), String> {
    gen_to(&argv, None)
}

/// Run a gen subcommand, writing to `w` (tests) or to --out/stdout.
pub fn gen_to(argv: &[String], w: Option<Box<dyn Write>>) -> Result<(), String> {
    let Some((sub, rest)) = argv.split_first() else {
        eprintln!("{HELP}");
        return Err("usage: missing gen subcommand".into());
    };
    if matches!(sub.as_str(), "--help" | "-h" | "help") {
        println!("{HELP}");
        return Ok(());
    }
    let a = Args::parse(rest, &["header", "no-header"])?;
    if a.has("help") {
        println!("{HELP}");
        return Ok(());
    }
    match sub.as_str() {
        "users" => tables::users(&a, w),
        "products" => tables::products(&a, w),
        "orders" => tables::orders(&a, w),
        "order-items" => tables::order_items(&a, w),
        "events" => stream::events(&a, w),
        "keys" => stream::keys(&a, w),
        "urls" => stream::urls(&a, w),
        "metrics" => stream::metrics(&a, w),
        "messages" => stream::messages(&a, w),
        "graph" => stream::graph(&a, w),
        "trace" => stream::trace(&a, w),
        "tree" => tables::tree(&a, w),
        o => Err(format!("usage: unknown gen subcommand '{o}'")),
    }
}

/// Flags shared by every generator.
pub struct Common {
    pub count: u64,
    pub seed: u64,
    pub start_id: u64,
}

/// Parse common flags, reject unknown flags, open the sink and write the header.
pub fn open(
    a: &Args,
    cols: &'static [&'static str],
    table: &str,
    default_count: u64,
    w: Option<Box<dyn Write>>,
) -> Result<(Sink, Common), String> {
    let c = Common { count: a.count("count", default_count)?, seed: a.count("seed", 42)?, start_id: a.count("start-id", 1)? };
    let fmt = Format::parse(a.str("format").unwrap_or("csv"))?;
    let table = a.str("table").unwrap_or(table).to_string();
    let header = !a.has("no-header");
    a.has("header");
    let out = a.str("out").unwrap_or("-").to_string();
    a.finish()?;
    let w: Box<dyn Write> = match w {
        Some(w) => w,
        None if out == "-" => Box::new(std::io::stdout().lock()),
        None => Box::new(std::fs::File::create(&out).map_err(|e| format!("cannot create {out}: {e}"))?),
    };
    let mut s = Sink::new(fmt, cols, table, w);
    if header && matches!(fmt, Format::Csv | Format::Tsv) {
        s.header();
    }
    Ok((s, c))
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::io::{self, Write};
    use std::sync::{Arc, Mutex};
    pub struct Shared(pub Arc<Mutex<Vec<u8>>>);
    impl Write for Shared {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    pub fn run_gen(args: &str) -> String {
        let store = Arc::new(Mutex::new(Vec::new()));
        let v: Vec<String> = args.split_whitespace().map(String::from).collect();
        super::gen_to(&v, Some(Box::new(Shared(store.clone())))).unwrap();
        let b = store.lock().unwrap().clone();
        String::from_utf8(b).unwrap()
    }
}

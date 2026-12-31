//! sdm: system-design-mastery toolbox. See CONTRACT.md. Dispatcher only; each subsystem owns its module.
mod backend;
mod generate;
mod load;
mod proxy;
mod sim;
mod util;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (cmd, rest) = match args.split_first() {
        Some((c, r)) => (c.as_str(), r.to_vec()),
        None => {
            eprintln!("usage: sdm <gen|load|backend|proxy|sim|util> ... (see tools/CONTRACT.md)");
            std::process::exit(2);
        }
    };
    let result = match cmd {
        "gen" => generate::run(rest),
        "load" => load::run(rest),
        "backend" => backend::run(rest),
        "proxy" => proxy::run(rest),
        "sim" => sim::run(rest),
        "util" => util::run(rest),
        "--help" | "-h" | "help" => {
            eprintln!("usage: sdm <gen|load|backend|proxy|sim|util> ... (see tools/CONTRACT.md)");
            Ok(())
        }
        other => {
            eprintln!("unknown command: {other}");
            std::process::exit(2);
        }
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(if e.starts_with("usage") { 2 } else { 1 });
    }
}

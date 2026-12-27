use tripawn::{selfplay, train, uci};

const HELP: &str = "tripawn                 speak UCI on stdin and stdout
tripawn bench [depth]   fixed searches: node count and speed
tripawn selfplay ...    play training games (see src/selfplay.rs)
tripawn train ...       train a network on them (see src/train.rs)";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None => uci::run(),
        Some("bench") => uci::bench(args.get(1).and_then(|d| d.parse().ok()).unwrap_or(7)),
        Some("selfplay") => selfplay::main(&args[1..]),
        Some("train") => train::main(&args[1..]),
        _ => println!("{HELP}"),
    }
}


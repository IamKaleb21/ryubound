//! `ryu-frontend <core.so> <rom.nds> [options]`: the emulator from the command line (see README).

fn main() {
    let result = ryu_frontend::parse_args(std::env::args().skip(1)).and_then(ryu_frontend::run);
    if let Err(err) = result {
        eprintln!("ryu-frontend: {err}");
        std::process::exit(1);
    }
}

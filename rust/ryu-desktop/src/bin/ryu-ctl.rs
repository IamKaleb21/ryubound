//! Talk to one `ryu-desktop --headless --control <socket>` session: `ryu-ctl <socket> <command…>`.
//!
//! The command is the words joined by spaces, exactly as `control::parse` reads them; the reply is
//! one JSON line, printed untouched. Exit status is 1 when the session answered `"ok": false`, so a
//! shell script can stop on a refused command.
//!
//! The control socket is a Unix socket, so this binary has nothing to do on platforms without one:
//! it prints an error and exits non-zero there.

#[cfg(unix)]
use std::io::{BufRead, BufReader, Write};
#[cfg(unix)]
use std::os::unix::net::UnixStream;

#[cfg(unix)]
fn main() {
    if let Err(err) = run() {
        eprintln!("ryu-ctl: {err}");
        std::process::exit(2);
    }
}

#[cfg(unix)]
fn run() -> Result<(), String> {
    let mut argv = std::env::args().skip(1);
    let socket = argv
        .next()
        .ok_or("usage: ryu-ctl <socket> <command…>")?;
    let command = argv.collect::<Vec<_>>().join(" ");
    if command.is_empty() {
        return Err("usage: ryu-ctl <socket> <command…>".to_string());
    }
    let mut stream = UnixStream::connect(&socket)
        .map_err(|err| format!("cannot connect to {socket}: {err}"))?;
    stream
        .write_all(format!("{command}\n").as_bytes())
        .map_err(|err| format!("cannot send the command: {err}"))?;
    stream
        .flush()
        .map_err(|err| format!("cannot send the command: {err}"))?;
    let mut reader = BufReader::new(stream);
    let mut reply = String::new();
    reader
        .read_line(&mut reply)
        .map_err(|err| format!("no reply: {err}"))?;
    if reply.is_empty() {
        return Err("the session closed without a reply".to_string());
    }
    print!("{}", reply.trim_end());
    println!();
    let ok = serde_json::from_str::<serde_json::Value>(&reply)
        .map(|value| value["ok"].as_bool() == Some(true))
        .unwrap_or(false);
    if !ok {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(not(unix))]
fn main() {
    eprintln!("ryu-ctl: the control socket is a Unix socket, not available on this platform");
    std::process::exit(2);
}

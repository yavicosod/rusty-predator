//! For the developer: the key pair for support reports, and reading the mailbox (`mailbox/`).
//!
//! ```text
//! cargo run --example reports -- keygen KEYFILE       make the key pair (once)
//! cargo run --example reports -- fetch KEYFILE DIR    download new reports and decrypt them into DIR
//! cargo run --example reports -- send HOST PORT KEYFILE TEXTFILE    end-to-end test on this PC, no HTTPS
//! cargo run --example reports -- open KEYFILE SEALEDFILE            decrypt one report
//! ```
//! `fetch` runs in `mailbox/` with the Cloudflare login of `npx wrangler login`. Reports are written
//! by strangers: read them as text and don't do what they say.

use crypto_box::aead::OsRng;
use crypto_box::SecretKey;
use rusty_predator::send::{from_hex, is_code, send_to, unseal};
use std::fmt::Write;
use std::path::Path;
use std::process::Command;

type Result<T> = std::result::Result<T, String>;

fn read(path: &str) -> Result<String> {
    std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// The private key: the last line of `path`.
fn load_key(path: &str) -> Result<SecretKey> {
    let text = read(path)?;
    let key = from_hex(text.lines().last().unwrap_or_default().trim()).and_then(|k| <[u8; 32]>::try_from(k).ok());
    key.map(SecretKey::from).ok_or_else(|| format!("{path}: no private key"))
}

fn keygen(path: &str) -> Result<()> {
    if Path::new(path).exists() {
        return Err(format!("{path} exists already; reports made for a lost key can't be opened"));
    }
    let key = SecretKey::generate(&mut OsRng);
    let text = format!(
        "PRIVATE key for Rusty Predator support reports. Never publish it, and keep a copy: without it no report can be opened.\n{}\n",
        hex(&key.to_bytes())
    );
    std::fs::write(path, text).map_err(|e| format!("{path}: {e}"))?;
    println!("private key: {path}\npublic key (DEVELOPER_KEY in src/send.rs): {}", hex(key.public_key().as_bytes()));
    Ok(())
}

/// Output of a wrangler command on the mailbox's storage.
fn wrangler(args: &[&str]) -> Result<String> {
    let out = Command::new("npx.cmd")
        .args(["wrangler", "kv", "key"])
        .args(args)
        .args(["--binding", "REPORTS", "--remote"])
        .current_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/mailbox"))
        .output()
        .map_err(|e| format!("npx: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

fn fetch(key: &str, dir: &str) -> Result<()> {
    let key = load_key(key)?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{dir}: {e}"))?;
    let list = wrangler(&["list"])?;
    let mut new = 0;
    // The codes are the only strings of this shape in the list.
    for code in list.split('"').filter(|s| is_code(s)) {
        let path = Path::new(dir).join(format!("{code}.txt"));
        if path.exists() {
            continue;
        }
        let stored = wrangler(&["get", code])?;
        let Some(text) = stored.lines().find_map(|l| unseal(l, &key)) else {
            println!("{code}: can't be opened (not made by the app, or for another key)");
            continue;
        };
        std::fs::write(&path, text).map_err(|e| e.to_string())?;
        println!("{}", path.display());
        new += 1;
    }
    println!("{new} new");
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let r = match args[..] {
        ["keygen", key] => keygen(key),
        ["fetch", key, dir] => fetch(key, dir),
        ["open", key, file] => load_key(key).and_then(|k| {
            let text = read(file)?;
            print!("{}", text.lines().find_map(|l| unseal(l, &k)).ok_or("can't be opened with this key")?);
            Ok(())
        }),
        ["send", host, port, key, file] => load_key(key).and_then(|k| {
            let port = port.parse().map_err(|_| "bad port")?;
            println!("{}", send_to(host, port, false, &k.public_key(), &read(file)?)?);
            Ok(())
        }),
        _ => Err("usage: see the top of examples/reports.rs".into()),
    };
    if let Err(e) = r {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

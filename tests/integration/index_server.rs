use super::fixture::batch_command;
use core::{
    fmt::Write as _,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use std::{
    io::{self, BufRead as _, BufReader, Write as _},
    net::{TcpListener, TcpStream},
    path::Path,
    process::Output,
    thread,
};
pub(super) const INDEX_CONFIG: &str = r#"{"dl":"{prefix}/{crate}/{version}"}"#;
pub(super) const USER_AGENT: &str = "batch-upgrade-fixture";
pub(super) const LIMITED_AGENT: &str = "batch-upgrade-fixture-limited";
pub(super) fn checksum() -> String {
    "0".repeat(64)
}
pub(super) fn invoke(
    folder: &Path,
    listener: &TcpListener,
    dry_run: bool,
    verbose: bool,
) -> io::Result<(Output, Vec<String>)> {
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let server = scope.spawn(|| serve(listener, &done));
        let mut command = batch_command(folder);
        command.args(["batch-upgrade", "--list", "lists/projects.txt"]);
        if dry_run {
            command.arg("--dry-run");
        }
        if verbose {
            command.arg("--verbose");
        }
        let output = command.output();
        done.store(true, Ordering::Release);
        Ok((
            output?,
            server.join().expect("sparse fixture server thread")?,
        ))
    })
}
fn serve(listener: &TcpListener, done: &AtomicBool) -> io::Result<Vec<String>> {
    let mut requests = Vec::new();
    while !done.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => requests.push(serve_entry(&stream)?),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(5));
            }
            Err(error) => return Err(error),
        }
    }
    Ok(requests)
}
fn serve_entry(mut stream: &TcpStream) -> io::Result<String> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut reader = BufReader::new(stream);
    let mut request = String::new();
    reader.read_line(&mut request)?;
    let mut line = String::new();
    let mut index_view = None;
    while reader.read_line(&mut line)? != 0 && line != "\r\n" {
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("user-agent")
        {
            index_view = match value.trim() {
                USER_AGENT => Some(false),
                LIMITED_AGENT => Some(true),
                _ => None,
            };
        }
        line.clear();
    }
    let Some(limited) = index_view else {
        stream.write_all(
            b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        )?;
        return Ok(request);
    };
    let package = request
        .split_whitespace()
        .nth(1)
        .and_then(|path| path.rsplit('/').next())
        .ok_or_else(|| io::Error::other("missing crate name in index request"))?;
    let body = if package == "config.json" {
        INDEX_CONFIG.replace("{prefix}", &format!("http://{}", stream.local_addr()?))
    } else {
        index_entries(package, limited)?
    };
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    Ok(request)
}
pub(super) fn index_entries(package: &str, limited: bool) -> io::Result<String> {
    let mut body = String::new();
    let checksum = checksum();
    let dependencies = if package == "batch-demo" {
        r#"[{"name":"batch-support","req":"1","features":[],"optional":false,"default_features":true,"kind":"normal"}]"#
    } else {
        "[]"
    };
    for (version, yanked, msrv) in [
        ("1.0.0", false, "1.85"),
        ("1.1.8", false, "1.85"),
        ("1.1.9", true, "1.85"),
        ("1.1.10-beta.1", false, "1.85"),
        ("1.2.1", false, "1.85"),
        ("1.9.0", false, "1.88"),
        ("2.0.0", false, "1.85"),
    ] {
        if limited && matches!(version, "1.2.1" | "1.9.0" | "2.0.0") {
            continue;
        }
        writeln!(
            body,
            r#"{{"name":"{package}","vers":"{version}","yanked":{yanked},"rust_version":"{msrv}","cksum":"{checksum}","deps":{dependencies},"features":{{}}}}"#
        ).map_err(io::Error::other)?;
    }
    Ok(body)
}

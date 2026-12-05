use core::{
    error::Error,
    fmt::Write as _,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use std::{
    fs,
    io::{self, BufRead as _, BufReader, Write as _},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Command, Output},
    thread,
};
const ROOT: &str = "\
[workspace]
members = ['member']
resolver = '3'
[workspace.dependencies]
shared = { package = 'batch-demo', version = '1.0.0' } # preserve
";
const MEMBER: &str = "\
[package]
name = 'member'
version = '0.1.0'
edition = '2024'
rust-version = '1.85'
[dependencies]
shared.workspace = true
";
const LEAF: &str = "\
[package]\r\n\
name = 'leaf'\r\n\
version = '0.1.0'\r\n\
edition = '2024'\r\n\
\r\n\
[target.'cfg(windows)'.build-dependencies.batch-demo]\r\n\
version = \"~1.1.0\" # keep CRLF\r\n\
";
#[test]
fn batch_reuses_index_entry_and_preserves_manifest_content() -> Result<(), Box<dyn Error>> {
    let fixture = tempfile::tempdir()?;
    let folder = fixture.path();
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    write_fixture(
        folder,
        ".cargo/config.toml",
        &format!(
            "[source.crates-io]\nreplace-with = 'test'\n[source.test]\nregistry = 'sparse+http://{}/'\n",
            listener.local_addr()?
        ),
    )?;
    let workspace_path = "work space/Cargo.toml";
    let leaf_path = "leaf/Cargo.toml";
    write_fixture(folder, workspace_path, ROOT)?;
    write_fixture(folder, "work space/member/Cargo.toml", MEMBER)?;
    write_fixture(folder, "work space/member/src/lib.rs", "")?;
    write_fixture(folder, "leaf/src/lib.rs", "")?;
    write_fixture(folder, leaf_path, LEAF)?;
    write_fixture(folder, "work space/Cargo.lock", "version = 4\n")?;
    write_fixture(
        folder,
        "lists/projects.txt",
        "\u{feff}../work space/member\r\n\r\n../leaf\r\n../work space\r\n",
    )?;
    for dry_run in [true, false] {
        let (output, requests) = invoke(folder, &listener, dry_run)?;
        let stdout = String::from_utf8(output.stdout)?;
        let stderr = String::from_utf8(output.stderr)?;
        assert!(output.status.success(), "{stdout}\n{stderr}");
        assert!(
            stderr.contains("inconsistent version requirements for batch-demo"),
            "{stderr}"
        );
        assert!(
            stderr.contains("workspace.dependencies] shared"),
            "{stderr}"
        );
        assert!(
            stderr.contains("build-dependencies] batch-demo"),
            "{stderr}"
        );
        assert!(
            stdout.contains("2 declarations in 2 of 3 manifests (1 unique registry queries)"),
            "{stdout}"
        );
        assert_eq!(requests, ["GET /ba/tc/batch-demo HTTP/1.1\r\n"]);
        let expected_root = if dry_run {
            ROOT.to_owned()
        } else {
            ROOT.replace("'1.0.0'", "'1.2.1'")
        };
        let expected_leaf = if dry_run {
            LEAF.to_owned()
        } else {
            LEAF.replace("~1.1.0", "~1.1.8")
        };
        assert_eq!(
            fs::read_to_string(folder.join(workspace_path))?,
            expected_root
        );
        assert_eq!(fs::read_to_string(folder.join(leaf_path))?, expected_leaf);
        assert_eq!(
            fs::read_to_string(folder.join("work space/member/Cargo.toml"))?,
            MEMBER
        );
        assert_eq!(
            fs::read_to_string(folder.join("work space/Cargo.lock"))?,
            "version = 4\n"
        );
    }
    fixture.close()?;
    Ok(())
}
fn write_fixture(folder: &Path, path: &str, text: &str) -> io::Result<()> {
    let output = folder.join(path);
    fs::create_dir_all(output.parent().expect("fixture path has a parent"))?;
    fs::write(output, text)
}
fn invoke(
    folder: &Path,
    listener: &TcpListener,
    dry_run: bool,
) -> io::Result<(Output, Vec<String>)> {
    let done = AtomicBool::new(false);
    thread::scope(|scope| {
        let server = scope.spawn(|| serve(listener, &done));
        let mut command = Command::new(env!("CARGO_BIN_EXE_cargo-batch-upgrade"));
        command
            .current_dir(folder)
            .env("NO_PROXY", "127.0.0.1")
            .args(["batch-upgrade", "--list", "lists/projects.txt"]);
        if dry_run {
            command.arg("--dry-run");
        }
        let output = command.output();
        done.store(true, Ordering::Release);
        let requests = server.join().expect("sparse fixture server thread")?;
        Ok((output?, requests))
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
    while reader.read_line(&mut line)? != 0 && line != "\r\n" {
        line.clear();
    }
    let mut body = String::new();
    let checksum = "0".repeat(64);
    for (version, yanked, msrv) in [
        ("1.1.8", false, "1.85"),
        ("1.1.9", true, "1.85"),
        ("1.1.10-beta.1", false, "1.85"),
        ("1.2.1", false, "1.85"),
        ("1.9.0", false, "1.88"),
        ("2.0.0", false, "1.85"),
    ] {
        writeln!(
            body,
            r#"{{"name":"batch-demo","vers":"{version}","yanked":{yanked},"rust_version":"{msrv}","cksum":"{checksum}","deps":[],"features":{{}}}}"#
        ).map_err(io::Error::other)?;
    }
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    Ok(request)
}

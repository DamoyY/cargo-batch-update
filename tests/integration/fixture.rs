use core::{
    error::Error,
    fmt::Write as _,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use gix::{
    ObjectId, Repository,
    actor::SignatureRef,
    objs::{
        Kind, Tree,
        tree::{Entry, EntryKind},
    },
    refs::transaction::PreviousValue,
};
use reqwest::Url;
use std::{
    fs,
    io::{self, BufRead as _, BufReader, Write as _},
    net::{TcpListener, TcpStream},
    path::Path,
    process::{Command, Output},
    thread,
};
pub(super) fn write_fixture(folder: &Path, path: &str, text: &str) -> io::Result<()> {
    let output = folder.join(path);
    fs::create_dir_all(output.parent().expect("fixture path has a parent"))?;
    fs::write(output, text)
}
pub(super) fn git_dependency(folder: &Path) -> Result<(Url, ObjectId), Box<dyn Error>> {
    let remote = folder.join("git dependency");
    let repo = gix::init(&remote)?;
    fs::write(repo.git_dir().join("HEAD"), "ref: refs/heads/updates\n")?;
    let manifest = repo.write_blob("[package]\nname = 'git-demo'\nversion = '0.1.0'\n")?;
    let lib = repo.write_blob("")?;
    let src = repo.write_object(Tree {
        entries: vec![entry("lib.rs", EntryKind::Blob, lib.detach())],
    })?;
    let commit = commit(
        &repo,
        vec![
            entry("Cargo.toml", EntryKind::Blob, manifest.detach()),
            entry("src", EntryKind::Tree, src.detach()),
        ],
    )?;
    repo.tag(
        "v1",
        commit,
        Kind::Commit,
        Some(author()),
        "Release",
        PreviousValue::MustNotExist,
    )?;
    let url = Url::from_directory_path(remote)
        .map_err(|()| io::Error::other("invalid Git fixture path"))?;
    Ok((url, commit))
}
pub(super) fn git_index(folder: &Path) -> Result<Url, Box<dyn Error>> {
    let path = folder.join("git index");
    let repo = gix::init_bare(&path)?;
    let data = repo.write_blob(index_entries("local-demo")?)?;
    let mut node = entry("local-demo", EntryKind::Blob, data.detach());
    for directory in ["ca", "lo"] {
        let subtree = repo.write_object(Tree {
            entries: vec![node],
        })?;
        node = entry(directory, EntryKind::Tree, subtree.detach());
    }
    commit(&repo, vec![node])?;
    Ok(Url::from_directory_path(path).map_err(|()| io::Error::other("invalid Git index path"))?)
}
fn entry(name: &str, kind: EntryKind, oid: ObjectId) -> Entry {
    Entry {
        mode: kind.into(),
        filename: name.into(),
        oid,
    }
}
fn author() -> SignatureRef<'static> {
    SignatureRef {
        name: "fixture".into(),
        email: "fixture@example.com".into(),
        time: "1 +0000",
    }
}
fn commit(repo: &Repository, entries: Vec<Entry>) -> gix::Result<ObjectId> {
    let tree = repo.write_object(Tree { entries })?;
    Ok(repo
        .commit_as(
            author(),
            author(),
            "HEAD",
            "Initial",
            tree,
            core::iter::empty::<ObjectId>(),
        )?
        .detach())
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
        let mut command = Command::new(env!("CARGO_BIN_EXE_cargo-batch-upgrade"));
        command
            .current_dir(folder)
            .env("NO_PROXY", "127.0.0.1")
            .env_remove("CLICOLOR_FORCE")
            .args(["batch-upgrade", "--list", "lists/projects.txt"]);
        if dry_run {
            command.arg("--dry-run");
        }
        if verbose {
            command.arg("--verbose");
        }
        let output = command.output();
        done.store(true, Ordering::Release);
        let mut requests = server.join().expect("sparse fixture server thread")?;
        requests.sort_unstable();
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
    let package = request
        .split_whitespace()
        .nth(1)
        .and_then(|path| path.rsplit('/').next())
        .ok_or_else(|| io::Error::other("missing crate name in index request"))?;
    let body = index_entries(package)?;
    write!(
        stream,
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )?;
    Ok(request)
}
fn index_entries(package: &str) -> io::Result<String> {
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
            r#"{{"name":"{package}","vers":"{version}","yanked":{yanked},"rust_version":"{msrv}","cksum":"{checksum}","deps":[],"features":{{}}}}"#
        ).map_err(io::Error::other)?;
    }
    Ok(body)
}

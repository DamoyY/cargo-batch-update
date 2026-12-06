use super::index_server::{INDEX_CONFIG, index_entries};
use cargo::util::IntoUrl as _;
use cargo_lock::Lockfile;
use core::error::Error;
use gix::{
    ObjectId, Repository,
    actor::SignatureRef,
    objs::{
        Kind, Tree,
        tree::{Entry, EntryKind},
    },
    refs::transaction::PreviousValue,
};
use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};
pub(super) fn write_fixture(folder: &Path, path: &str, text: &str) -> io::Result<()> {
    let output = folder.join(path);
    fs::create_dir_all(output.parent().expect("fixture path has a parent"))?;
    fs::write(output, text)
}
pub(super) fn vendor(
    folder: &Path,
    name: &str,
    version: &str,
    dependencies: &str,
) -> io::Result<()> {
    let directory = format!("vendor/{name}-{version}");
    write_fixture(
        folder,
        &format!("{directory}/Cargo.toml"),
        &format!(
            "[package]\nname = '{name}'\nversion = '{version}'\nedition = '2024'\n[dependencies]\n{dependencies}\n"
        ),
    )?;
    write_fixture(folder, &format!("{directory}/src/lib.rs"), "")?;
    write_fixture(
        folder,
        &format!("{directory}/.cargo-checksum.json"),
        r#"{"files":{},"package":null}"#,
    )
}
pub(super) fn locked_version(lock: &Lockfile, name: &str) -> String {
    lock.packages
        .iter()
        .find(|package| package.name.as_str() == name)
        .expect("package in Cargo.lock")
        .version
        .to_string()
}
pub(super) fn git_dependency(folder: &Path) -> Result<(String, ObjectId), Box<dyn Error>> {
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
    Ok((remote.into_url()?.to_string(), commit))
}
pub(super) fn git_index(folder: &Path) -> Result<String, Box<dyn Error>> {
    let path = folder.join("git index");
    let repo = gix::init_bare(&path)?;
    let data = repo.write_blob(index_entries("local-demo", false)?)?;
    let mut node = entry("local-demo", EntryKind::Blob, data.detach());
    for directory in ["ca", "lo"] {
        let subtree = repo.write_object(Tree {
            entries: vec![node],
        })?;
        node = entry(directory, EntryKind::Tree, subtree.detach());
    }
    let config = repo.write_blob(INDEX_CONFIG.replace("{prefix}", "https://example.invalid"))?;
    commit(
        &repo,
        vec![entry("config.json", EntryKind::Blob, config.detach()), node],
    )?;
    Ok(path.into_url()?.to_string())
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
pub(super) fn batch_command(folder: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_cargo-batch-upgrade"));
    let missing_cargo =
        PathBuf::from("nonexistent-cargo").with_extension(std::env::consts::EXE_EXTENSION);
    command
        .current_dir(folder)
        .env("CARGO", folder.join(missing_cargo))
        .env("CARGO_NET_GIT_FETCH_WITH_CLI", "false")
        .env("NO_PROXY", "127.0.0.1")
        .env_remove("CLICOLOR_FORCE");
    command
}

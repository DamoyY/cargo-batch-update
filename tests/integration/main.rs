use core::error::Error;
use std::{fs, net::TcpListener};
mod fixture;
mod index_server;
mod registry_scope;
mod upgrade_flow;
use cargo_lock::Lockfile;
use fixture::{git_dependency, git_index, locked_version, write_fixture};
use index_server::{USER_AGENT, checksum, invoke};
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
[dependencies]\r\n\
floating = '*'\r\n\
local-demo = { path = '../local', version = '~3.2.0' }\r\n\
[dev-dependencies]\r\n\
bounded = '>=1, <2'\r\n\
";
const LOCAL: &str = "[package]\nname = 'local-demo'\nversion = '3.2.1'\nedition = '2024'\n";
const LOCK: &str = concat!(
    "version = 4\n[[package]]\nname = 'leaf'\nversion = '0.1.0'\n",
    "dependencies = ['bounded', 'floating']\n",
    "[[package]]\nname = 'bounded'\nversion = '1.1.8'\n",
    "source = 'registry+https://github.com/rust-lang/crates.io-index'\n",
    "[[package]]\nname = 'floating'\nversion = '1.2.1'\n",
    "source = 'registry+https://github.com/rust-lang/crates.io-index'\n",
);
fn workspace_lock() -> String {
    let checksum = checksum();
    format!(
        "version = 4\n\
        [[package]]\nname = 'member'\nversion = '0.1.0'\ndependencies = ['batch-demo']\n\
        [[package]]\nname = 'batch-demo'\nversion = '1.0.0'\n\
        source = 'registry+https://github.com/rust-lang/crates.io-index'\n\
        checksum = '{checksum}'\ndependencies = ['batch-support']\n\
        [[package]]\nname = 'batch-support'\nversion = '1.0.0'\n\
        source = 'registry+https://github.com/rust-lang/crates.io-index'\nchecksum = '{checksum}'\n"
    )
}
#[test]
fn upgrades_multiple_workspaces() -> Result<(), Box<dyn Error>> {
    let fixture = tempfile::tempdir()?;
    let folder = fixture.path();
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let index = git_index(folder)?;
    write_fixture(
        folder,
        ".cargo/config.toml",
        &format!(
            "[source.crates-io]\nreplace-with = 'test'\n[source.test]\nregistry = 'sparse+http://{}/'\n[registries.test-git]\nindex = '{index}'\n[http]\nuser-agent = '{USER_AGENT}'\n[unstable]\ngit = false\ngitoxide = false\n[term.progress]\nwhen = 'always'\nwidth = 80\n",
            listener.local_addr()?
        ),
    )?;
    let workspace_path = "work space/Cargo.toml";
    let leaf_path = "leaf/Cargo.toml";
    write_fixture(folder, workspace_path, ROOT)?;
    write_fixture(folder, "work space/member/Cargo.toml", MEMBER)?;
    write_fixture(folder, "work space/member/src/lib.rs", "")?;
    write_fixture(folder, "local/Cargo.toml", LOCAL)?;
    write_fixture(folder, "local/src/lib.rs", "")?;
    write_fixture(folder, "leaf/src/lib.rs", "")?;
    let (url, commit) = git_dependency(folder)?;
    let leaf = format!(
        "{LEAF}git-demo = {{ git = '{url}', branch = 'updates' }}\r\n\
        git-tag = {{ package = 'git-demo', git = '{url}', tag = 'v1' }}\r\n\
        git-head = {{ package = 'git-demo', git = '{url}' }}\r\n\
        git-index-demo = {{ package = 'local-demo', version = '~1.1.0', registry = 'test-git' }}\r\n",
    );
    write_fixture(folder, leaf_path, &leaf)?;
    write_fixture(folder, "leaf/Cargo.lock", LOCK)?;
    let original_workspace_lock = workspace_lock();
    write_fixture(folder, "work space/Cargo.lock", &original_workspace_lock)?;
    write_fixture(
        folder,
        "lists/projects.txt",
        "\u{feff}../work space/member\r\n\r\n../leaf\r\n../work space\r\n",
    )?;
    for (dry_run, verbose) in [(true, false), (true, true), (false, false)] {
        let (output, requests) = invoke(folder, &listener, dry_run, verbose)?;
        let stdout = String::from_utf8(output.stdout)?.replace('\\', "/");
        let stderr = String::from_utf8(output.stderr)?;
        assert!(output.status.success(), "{stdout}\n{stderr}");
        assert_output(&stdout, &stderr, dry_run, verbose, commit);
        assert!(
            stderr.contains("inconsistent version requirements for batch-demo")
                && stderr.contains("workspace.dependencies] shared")
                && stderr.contains("build-dependencies] batch-demo"),
            "{stderr}"
        );
        for request in ["/ba/tc/batch-demo", "/bo/un/bounded", "/fl/oa/floating"] {
            assert!(
                requests.iter().any(|entry| entry.contains(request)),
                "{requests:?}"
            );
        }
        let workspace_manifest = fs::read_to_string(folder.join(workspace_path))?;
        let leaf_manifest = fs::read_to_string(folder.join(leaf_path))?;
        assert_eq!(
            fs::read_to_string(folder.join("work space/member/Cargo.toml"))?,
            MEMBER
        );
        let root_lock_path = folder.join("work space/Cargo.lock");
        let leaf_lock_path = folder.join("leaf/Cargo.lock");
        if dry_run {
            assert_eq!(workspace_manifest, ROOT);
            assert_eq!(leaf_manifest, leaf);
            assert_eq!(fs::read_to_string(root_lock_path)?, original_workspace_lock);
            assert_eq!(fs::read_to_string(leaf_lock_path)?, LOCK);
        } else {
            assert_eq!(workspace_manifest, ROOT.replace("'1.0.0'", "'1.2.1'"));
            assert_eq!(leaf_manifest, leaf.replace("~1.1.0", "~1.1.8"));
            let workspace_lock = Lockfile::load(root_lock_path)?;
            assert_eq!(locked_version(&workspace_lock, "batch-demo"), "1.2.1");
            assert_eq!(locked_version(&workspace_lock, "batch-support"), "1.2.1");
            let leaf_lock = Lockfile::load(leaf_lock_path)?;
            assert_eq!(locked_version(&leaf_lock, "floating"), "2.0.0");
            assert_eq!(locked_version(&leaf_lock, "bounded"), "1.9.0");
        }
    }
    fixture.close()?;
    Ok(())
}
fn assert_output(stdout: &str, stderr: &str, dry_run: bool, verbose: bool, commit: gix::ObjectId) {
    let action = if dry_run { "Dry run" } else { "Updated" };
    assert!(
        stdout.contains(&format!(
            "{action} · 3 changes in 2/3 manifests · 9 checked · 9 lookups · 2 lockfiles"
        )),
        "{stdout}"
    );
    assert!(
        stdout.contains("work space/Cargo.toml\n  shared  1.0.0 → 1.2.1  [workspace.dependencies]"),
        "{stdout}"
    );
    assert!(
        stdout.contains(
            "work space/Cargo.lock\n  batch-demo  1.0.0 → 1.2.1\n  batch-support  1.0.0 → 1.2.1"
        ),
        "{stdout}"
    );
    for stage in [
        "Discover 3 inputs",
        "Read     3 manifests",
        "Resolve  9 lookups",
        "Check    9 declarations",
        "Lock     2 workspaces",
    ] {
        assert!(stderr.contains(stage), "{stderr}");
    }
    assert_eq!(stderr.contains("Write    4 files"), !dry_run, "{stderr}");
    assert!(!stderr.contains(['\x1b', '\r']), "{stderr}");
    assert!(!stdout.contains('\x1b'), "{stdout}");
    let cargo_statuses = ["Updating", "Blocking", "Locking", "Downloading"];
    assert!(
        !cargo_statuses
            .iter()
            .any(|status| stderr.contains(status) || stdout.contains(status)),
        "{stdout}\n{stderr}"
    );
    if verbose {
        assert!(
            stdout.contains("[dependencies] floating  ·  requires *, locked 1.2.1, latest eligible 2.0.0")
                && stdout.contains("[dev-dependencies] bounded  ·  requires >=1, <2, locked 1.1.8, latest eligible 1.9.0")
                && stdout.contains("[dependencies] local-demo  ·  local version 3.2.1"),
            "{stdout}"
        );
        assert_eq!(
            stdout.matches(&format!("Git reference {commit}")).count(),
            3
        );
    } else {
        assert!(!stdout.contains("latest eligible"), "{stdout}");
    }
}

use core::error::Error;
use std::{fs, net::TcpListener};
mod fixture;
use fixture::{git_dependency, git_index, invoke, write_fixture};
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
const LOCK: &str = "\
version = 4
[[package]]
name = 'leaf'
version = '0.1.0'
dependencies = ['bounded', 'floating']
[[package]]
name = 'bounded'
version = '1.1.8'
source = 'registry+https://github.com/rust-lang/crates.io-index'
[[package]]
name = 'floating'
version = '1.2.1'
source = 'registry+https://github.com/rust-lang/crates.io-index'
";
#[test]
fn batch_checks_sources_and_reuses_registry_entries() -> Result<(), Box<dyn Error>> {
    let fixture = tempfile::tempdir()?;
    let folder = fixture.path();
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let index = git_index(folder)?;
    write_fixture(
        folder,
        ".cargo/config.toml",
        &format!(
            "[source.crates-io]\nreplace-with = 'test'\n[source.test]\nregistry = 'sparse+http://{}/'\n[registries.test-git]\nindex = '{index}'\n",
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
    write_fixture(folder, "work space/Cargo.lock", "version = 4\n")?;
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
            stderr.contains("inconsistent version requirements for local-demo")
                && stderr.contains("[dependencies] local-demo = \"~3.2.0\"")
                && stderr.contains("[dev-dependencies] git-index-demo = \"~1.1.0\""),
            "{stderr}"
        );
        assert_eq!(
            requests,
            [
                "GET /ba/tc/batch-demo HTTP/1.1\r\n",
                "GET /bo/un/bounded HTTP/1.1\r\n",
                "GET /fl/oa/floating HTTP/1.1\r\n",
            ]
        );
        let expected_root = if dry_run {
            ROOT.to_owned()
        } else {
            ROOT.replace("'1.0.0'", "'1.2.1'")
        };
        let expected_leaf = if dry_run {
            leaf.clone()
        } else {
            leaf.replace("~1.1.0", "~1.1.8")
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
        assert_eq!(fs::read_to_string(folder.join("leaf/Cargo.lock"))?, LOCK);
    }
    fixture.close()?;
    Ok(())
}
fn assert_output(stdout: &str, stderr: &str, dry_run: bool, verbose: bool, commit: gix::ObjectId) {
    let action = if dry_run { "Dry run" } else { "Updated" };
    assert!(
        stdout.contains(&format!(
            "{action} · 3 changes in 2/3 manifests · 9 checked · 6 lookups"
        )),
        "{stdout}"
    );
    assert!(
        stdout.contains("work space/Cargo.toml\n  shared  1.0.0 → 1.2.1  [workspace.dependencies]"),
        "{stdout}"
    );
    for stage in [
        "Discover 3 inputs",
        "Read     3 manifests",
        "Resolve  6 lookups",
        "Check    9 declarations",
    ] {
        assert!(stderr.contains(stage), "{stderr}");
    }
    assert_eq!(
        stderr.contains("Write    2 manifests"),
        !dry_run,
        "{stderr}"
    );
    assert!(!stderr.contains(['\x1b', '\r']), "{stderr}");
    assert!(!stdout.contains('\x1b'), "{stdout}");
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
        assert_eq!(stdout.lines().filter(|line| line.contains('→')).count(), 3);
    }
}

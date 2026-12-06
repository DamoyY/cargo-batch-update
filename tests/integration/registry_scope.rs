use super::{
    fixture::write_fixture,
    index_server::{LIMITED_AGENT, USER_AGENT, invoke},
};
use core::error::Error;
use std::net::TcpListener;
#[test]
fn shares_sparse_queries_between_workspaces_with_matching_settings() -> Result<(), Box<dyn Error>> {
    let fixture = tempfile::tempdir()?;
    let folder = fixture.path();
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    write_fixture(
        folder,
        ".cargo/config.toml",
        &format!(
            "[source.crates-io]\nreplace-with = 'test'\n[source.test]\nregistry = 'sparse+http://{}/'\n[http]\nuser-agent = '{USER_AGENT}'\n",
            listener.local_addr()?
        ),
    )?;
    write_fixture(
        folder,
        "limited/.cargo/config.toml",
        &format!("[http]\nuser-agent = '{LIMITED_AGENT}'\n"),
    )?;
    for name in ["first", "second", "limited"] {
        write_fixture(
            folder,
            &format!("{name}/Cargo.toml"),
            &format!(
                "[package]\nname = '{name}'\nversion = '0.1.0'\nedition = '2024'\nrust-version = '1.85'\n[dependencies]\nbatch-demo = '1.0.0'\n"
            ),
        )?;
        write_fixture(folder, &format!("{name}/src/lib.rs"), "")?;
    }
    write_fixture(
        folder,
        "lists/projects.txt",
        "../first\n../limited\n../second\n",
    )?;
    let (output, requests) = invoke(folder, &listener, true, false)?;
    let stdout = String::from_utf8(output.stdout)?.replace('\\', "/");
    let stderr = String::from_utf8(output.stderr)?;
    assert!(output.status.success(), "{stdout}\n{stderr}");
    for (name, version) in [
        ("first", "1.2.1"),
        ("second", "1.2.1"),
        ("limited", "1.1.8"),
    ] {
        assert!(
            stdout.contains(&format!(
                "{name}/Cargo.toml\n  batch-demo  1.0.0 → {version}"
            )),
            "{stdout}"
        );
        assert!(
            stdout.contains(&format!(
                "{name}/Cargo.lock\n  batch-demo  — → {version}\n  batch-support  — → {version}"
            )),
            "{stdout}"
        );
    }
    for entry in ["/config.json", "/ba/tc/batch-demo", "/ba/tc/batch-support"] {
        assert_eq!(
            requests
                .iter()
                .filter(|request| request.contains(entry))
                .count(),
            2,
            "{requests:?}"
        );
    }
    fixture.close()?;
    Ok(())
}

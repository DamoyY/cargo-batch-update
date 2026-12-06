use super::fixture::{batch_command, write_fixture};
use core::error::Error;
use std::{fs, path::Path};
const PROJECT: &str = "\
[package]
name = 'project'
version = '0.1.0'
edition = '2024'
rust-version = '1.85'
[dependencies]
bridge = '1.0.0'
";
const CONFIG: &str = "\
[source.crates-io]
replace-with = 'local-depot'
[source.local-depot]
directory = 'vendor'
[resolver]
lockfile-path = 'locks/Cargo.lock'
";
#[test]
fn previews_a_new_lockfile_and_blocks_unresolvable_upgrades() -> Result<(), Box<dyn Error>> {
    let fixture = tempfile::tempdir()?;
    let folder = fixture.path();
    write_fixture(folder, "Cargo.toml", PROJECT)?;
    write_fixture(folder, "src/lib.rs", "")?;
    write_fixture(folder, ".cargo/config.toml", CONFIG)?;
    vendor(folder, "bridge", "1.0.0", "helper = '1'")?;
    vendor(folder, "helper", "1.0.0", "")?;
    let preview = batch_command(folder).arg("--dry-run").output()?;
    assert!(
        preview.status.success(),
        "{}",
        String::from_utf8_lossy(&preview.stderr)
    );
    assert!(String::from_utf8_lossy(&preview.stdout).contains("helper  — → 1.0.0"));
    assert!(!folder.join("locks").exists());
    assert_eq!(fs::read_to_string(folder.join("Cargo.toml"))?, PROJECT);
    let initial = batch_command(folder).output()?;
    assert!(
        initial.status.success(),
        "{}",
        String::from_utf8_lossy(&initial.stderr)
    );
    let lock_path = folder.join("locks/Cargo.lock");
    let old_lockfile = fs::read_to_string(&lock_path)?;
    vendor(folder, "helper", "1.1.0", "")?;
    let update = batch_command(folder).output()?;
    assert!(
        update.status.success(),
        "{}",
        String::from_utf8_lossy(&update.stderr)
    );
    assert!(String::from_utf8_lossy(&update.stdout).contains("helper  1.0.0 → 1.1.0"));
    let upgraded_lockfile = fs::read_to_string(&lock_path)?;
    assert_ne!(old_lockfile, upgraded_lockfile);
    let unchanged = batch_command(folder).output()?;
    assert!(unchanged.status.success(), "{unchanged:?}");
    assert!(String::from_utf8_lossy(&unchanged.stdout).contains("No changes"));
    vendor(folder, "bridge", "1.1.0", "helper = '2'")?;
    let blocked = batch_command(folder).output()?;
    assert!(!blocked.status.success());
    let stderr = String::from_utf8_lossy(&blocked.stderr);
    assert!(
        stderr.contains("could not resolve upgraded dependencies") && stderr.contains("helper"),
        "{stderr}"
    );
    assert_eq!(fs::read_to_string(folder.join("Cargo.toml"))?, PROJECT);
    assert_eq!(fs::read_to_string(lock_path)?, upgraded_lockfile);
    fixture.close()?;
    Ok(())
}
#[test]
fn rejects_workspaces_with_the_same_lockfile_destination() -> Result<(), Box<dyn Error>> {
    let fixture = tempfile::tempdir()?;
    let folder = fixture.path();
    write_fixture(
        folder,
        ".cargo/config.toml",
        "[resolver]\nlockfile-path = 'locks/Cargo.lock'\n",
    )?;
    for name in ["first", "second"] {
        write_fixture(
            folder,
            &format!("{name}/Cargo.toml"),
            &format!("[package]\nname = '{name}'\nversion = '0.1.0'\n"),
        )?;
        write_fixture(folder, &format!("{name}/src/lib.rs"), "")?;
    }
    let output = batch_command(folder).args(["first", "second"]).output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("workspaces share a Cargo.lock destination"),
        "{stderr}"
    );
    assert!(!folder.join("locks").exists());
    fixture.close()?;
    Ok(())
}
fn vendor(folder: &Path, name: &str, version: &str, dependencies: &str) -> std::io::Result<()> {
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

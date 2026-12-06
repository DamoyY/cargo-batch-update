use super::fixture::{batch_command, vendor, write_fixture};
use core::error::Error;
use std::fs;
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
    write_fixture(folder, "independent/Cargo.toml", PROJECT)?;
    write_fixture(folder, "independent/src/lib.rs", "")?;
    write_fixture(folder, "independent/.cargo/config.toml", CONFIG)?;
    vendor(&folder.join("independent"), "bridge", "1.1.0", "")?;
    let output = batch_command(folder)
        .args(["first", "independent", "second"])
        .output()?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success(), "{stderr}");
    assert!(
        stderr.contains("workspaces share a Cargo.lock destination"),
        "{stderr}"
    );
    assert!(!folder.join("locks").exists());
    assert!(folder.join("independent/locks/Cargo.lock").is_file());
    fixture.close()?;
    Ok(())
}
#[test]
fn upgrades_healthy_workspaces_in_a_batch_with_failures() -> Result<(), Box<dyn Error>> {
    let fixture = tempfile::tempdir()?;
    let folder = fixture.path();
    for name in [
        "healthy",
        "bad-lock",
        "bad-lookup",
        "unresolvable",
        "read-only",
    ] {
        let project = folder.join(name);
        write_fixture(&project, "Cargo.toml", PROJECT)?;
        write_fixture(&project, "src/lib.rs", "")?;
        write_fixture(&project, ".cargo/config.toml", CONFIG)?;
        if name != "bad-lookup" {
            let dependencies = if name == "unresolvable" {
                "absent = '1'"
            } else {
                ""
            };
            vendor(&project, "bridge", "1.1.0", dependencies)?;
        }
    }
    let corrupt = folder.join("bad-lock");
    write_fixture(&corrupt, "Cargo.toml", &PROJECT.replace("1.0.0", "1.0.1"))?;
    write_fixture(&corrupt, "locks/Cargo.lock", "invalid TOML")?;
    let read_only_manifest = folder.join("read-only/Cargo.toml");
    let writable = fs::metadata(&read_only_manifest)?.permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&read_only_manifest, read_only)?;
    let run = batch_command(folder)
        .args([
            "missing",
            "bad-lock",
            "healthy",
            "bad-lookup",
            "unresolvable",
            "read-only",
            "--list",
            "missing.txt",
        ])
        .output();
    fs::set_permissions(&read_only_manifest, writable)?;
    let output = run?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(!output.status.success());
    let warning = stderr
        .find("inconsistent version requirements for bridge")
        .unwrap();
    assert!(warning < stderr.find("Resolve ").unwrap(), "{stderr}");
    for message in [
        "could not read project list",
        "could not resolve path",
        "could not load Cargo resolution",
        "dependency checks failed",
        "could not resolve upgraded dependencies",
        "project file is read-only",
    ] {
        assert!(stderr.contains(message), "{message}\n{stderr}");
    }
    assert!(stdout.contains("Partially updated"), "{stdout}\n{stderr}");
    assert!(
        stdout.contains("2 failed inputs") && stdout.contains("4 failed workspaces"),
        "{stdout}"
    );
    assert_eq!(
        fs::read_to_string(folder.join("healthy/Cargo.toml"))?,
        PROJECT.replace("1.0.0", "1.1.0")
    );
    assert!(folder.join("healthy/locks/Cargo.lock").is_file());
    for name in ["bad-lookup", "unresolvable", "read-only"] {
        assert_eq!(
            fs::read_to_string(folder.join(name).join("Cargo.toml"))?,
            PROJECT
        );
        assert!(!folder.join(name).join("locks/Cargo.lock").exists());
    }
    assert_eq!(
        fs::read_to_string(corrupt.join("locks/Cargo.lock"))?,
        "invalid TOML"
    );
    fixture.close()?;
    Ok(())
}

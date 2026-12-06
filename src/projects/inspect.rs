use super::{ManifestInput, Member, Workspace, canonical, parent};
use crate::{
    Failure, Result,
    engine::{self, Engine},
    files,
    lookup::versions,
};
use alloc::collections::BTreeMap;
use error_stack::{Report, ResultExt as _};
use std::path::{Path, PathBuf};
pub(super) fn root(dir: &Path) -> Result<(PathBuf, PathBuf, Option<Engine>)> {
    let path = canonical(&dir.join("Cargo.toml"))?;
    let probe = Engine::new(parent(&path)?)?;
    let root_path = probe
        .diagnose(engine::result(
            cargo::workspace::find_workspace_root(&path, probe.context()),
            "could not locate Cargo workspace root",
        ))
        .attach_with(|| path.display().to_string())?;
    let root = match root_path {
        Some(found) if found != path => canonical(&found)?,
        _ => path.clone(),
    };
    let engine = (path == root).then_some(probe);
    Ok((path, root, engine))
}
pub(super) fn workspace(root_manifest: &Path, probe: Option<Engine>) -> Result<Workspace> {
    let engine = probe
        .map_or_else(|| Engine::new(parent(root_manifest)?), Ok)?
        .with_proxy()?;
    let (manifests, lock_path) = engine.diagnose((|| {
        let workspace = engine::workspace(root_manifest, engine.context())?;
        let lock_path = workspace.lock_root().as_path_unlocked().join("Cargo.lock");
        let mut manifests = BTreeMap::new();
        for package in workspace.members() {
            let member = Member {
                msrv: versions::rust_version(package.summary()),
                id: package.package_id(),
                dependencies: package.dependencies().to_vec(),
            };
            let path = canonical(package.manifest_path())?;
            let contents = manifest_contents(package.manifest().contents(), &path)?;
            manifests.insert(
                path,
                ManifestInput {
                    contents,
                    member: Some(member),
                },
            );
        }
        if !manifests.contains_key(root_manifest) {
            manifests.insert(
                root_manifest.to_owned(),
                ManifestInput {
                    contents: manifest_contents(workspace.root_maybe().contents(), root_manifest)?,
                    member: None,
                },
            );
        }
        Ok((manifests, lock_path))
    })())?;
    let lock_destination = files::destination(&lock_path)?;
    let cargo_home = files::destination(engine.context().cargo_home().as_path_unlocked())?;
    Ok(Workspace {
        engine,
        root_manifest: root_manifest.to_owned(),
        manifests,
        lock_path,
        lock_destination,
        cargo_home,
    })
}
fn manifest_contents(contents: Option<&str>, path: &Path) -> Result<String> {
    contents.map(str::to_owned).ok_or_else(|| {
        Report::new(Failure("Cargo did not preserve the manifest contents"))
            .attach(path.display().to_string())
    })
}

use super::{Member, Workspace, canonical, parent};
use crate::{
    Result,
    engine::{self, Engine},
    files,
    lookup::versions,
};
use alloc::collections::BTreeMap;
use error_stack::ResultExt as _;
use std::path::{Path, PathBuf};
pub(super) fn root(dir: &Path) -> Result<(PathBuf, PathBuf)> {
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
    Ok((path, root))
}
pub(super) fn workspace(root_manifest: &Path) -> Result<Workspace> {
    let engine = Engine::new(parent(root_manifest)?)?.with_proxy()?;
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
            manifests.insert(canonical(package.manifest_path())?, Some(member));
        }
        manifests.entry(root_manifest.to_owned()).or_insert(None);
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

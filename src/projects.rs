use crate::{
    Failure, Result,
    engine::{self, Engine},
    files::Snapshot,
    lookup::versions,
    manifest::Section,
    output::Phase,
};
use alloc::collections::{BTreeMap, BTreeSet};
use cargo::{
    ops,
    resolver::Resolve,
    workspace::{Dependency, PackageId},
};
use error_stack::{Report, ResultExt as _};
use semver::Version;
use std::{
    fs,
    path::{Path, PathBuf},
};
pub(super) struct Workspace {
    pub engine: Engine,
    pub root_manifest: PathBuf,
    pub manifests: BTreeMap<PathBuf, Option<Member>>,
    pub lockfile: Snapshot,
    pub resolved: Option<Resolve>,
}
pub(super) struct Member {
    pub msrv: Option<Version>,
    pub locked: Vec<PackageId>,
    pub dependencies: Vec<Dependency>,
}
impl Workspace {
    pub fn dependency_path<'workspace>(
        &'workspace self,
        member: Option<&'workspace Member>,
        key: &str,
        section: &Section,
    ) -> Option<PathBuf> {
        let mut members = self.manifests.values().filter_map(Option::as_ref);
        if *section == Section::Workspace {
            members.find_map(|entry| entry.dependency_path(key, None))
        } else {
            member?.dependency_path(key, Some(section))
        }
    }
}
impl Member {
    fn dependency_path(&self, key: &str, section: Option<&Section>) -> Option<PathBuf> {
        self.dependencies.iter().find_map(|dependency| {
            if dependency.name_in_toml().as_str() != key
                || section.is_some_and(|entry| !entry.matches(dependency))
            {
                return None;
            }
            dependency.source_id().local_path()
        })
    }
}
pub(super) fn discover(dirs: Vec<PathBuf>, list: Option<&Path>) -> Result<Vec<Workspace>> {
    let inputs = project_dirs(dirs, list)?;
    let progress = Phase::start("Discover", inputs.len(), "input");
    let mut known_manifests = BTreeSet::new();
    let mut lockfiles = BTreeMap::<PathBuf, PathBuf>::new();
    let mut workspaces = Vec::new();
    for dir in inputs {
        let path = canonical(&dir.join("Cargo.toml"))?;
        if !known_manifests.contains(&path) {
            let workspace = inspect(&path)?;
            let destination = workspace.lockfile.destination()?;
            if let Some(conflict) = lockfiles.get(&destination) {
                return Err(
                    Report::new(Failure("workspaces share a Cargo.lock destination"))
                        .attach(format!("lockfile: {}", destination.display()))
                        .attach(format!(
                            "workspaces: {}, {}",
                            conflict.display(),
                            workspace.root_manifest.display()
                        )),
                );
            }
            lockfiles.insert(destination, workspace.root_manifest.clone());
            known_manifests.extend(workspace.manifests.keys().cloned());
            workspaces.push(workspace);
        }
        progress.advance();
    }
    Ok(workspaces)
}
fn project_dirs(mut dirs: Vec<PathBuf>, list: Option<&Path>) -> Result<Vec<PathBuf>> {
    if let Some(list_path) = list {
        let absolute_list = std::path::absolute(list_path)
            .change_context(Failure("could not resolve project list"))
            .attach_with(|| list_path.display().to_string())?;
        let contents = fs::read_to_string(&absolute_list)
            .change_context(Failure("could not read project list"))
            .attach_with(|| absolute_list.display().to_string())?;
        let base = parent(&absolute_list)?;
        dirs.extend(
            contents
                .trim_start_matches('\u{feff}')
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .map(|line| base.join(line)),
        );
        if dirs.is_empty() {
            return Err(Report::new(Failure("project list contains no directories"))
                .attach(absolute_list.display().to_string()));
        }
    }
    if dirs.is_empty() {
        dirs.push(PathBuf::from("."));
    }
    Ok(dirs)
}
fn inspect(path: &Path) -> Result<Workspace> {
    let input_root = parent(path)?;
    let probe = Engine::new(input_root)?;
    let root_path = probe
        .diagnose(engine::result(
            cargo::workspace::find_workspace_root(path, probe.context()),
            "could not locate Cargo workspace root",
        ))
        .attach_with(|| path.display().to_string())?;
    let root_manifest = match root_path.as_deref() {
        Some(root) if root != path => canonical(root)?,
        _ => path.to_path_buf(),
    };
    let root = parent(&root_manifest)?;
    let engine = if root == input_root {
        probe
    } else {
        Engine::new(root)?
    }
    .with_proxy()?;
    let (manifests, lockfile, resolved) = engine.diagnose((|| {
        let workspace = engine::workspace(path, engine.context())?;
        let lockfile = Snapshot::read(workspace.lock_root().as_path_unlocked().join("Cargo.lock"))?;
        let resolved = engine::result(
            ops::load_pkg_lockfile(&workspace),
            "could not load Cargo resolution",
        )?;
        lockfile.verify()?;
        let manifests = workspace_manifests(&workspace, &root_manifest, resolved.as_ref())?;
        Ok((manifests, lockfile, resolved))
    })())?;
    Ok(Workspace {
        engine,
        root_manifest,
        manifests,
        lockfile,
        resolved,
    })
}
fn workspace_manifests(
    workspace: &cargo::workspace::Workspace<'_>,
    root_manifest: &Path,
    resolved: Option<&Resolve>,
) -> Result<BTreeMap<PathBuf, Option<Member>>> {
    let mut manifests = BTreeMap::new();
    for package in workspace.members() {
        let locked = resolved
            .into_iter()
            .flat_map(|resolve| resolve.deps(package.package_id()).map(|(dep, _)| dep))
            .collect();
        let member = Member {
            msrv: versions::rust_version(package.summary()),
            locked,
            dependencies: package.dependencies().to_vec(),
        };
        manifests.insert(canonical(package.manifest_path())?, Some(member));
    }
    manifests.entry(root_manifest.to_owned()).or_insert(None);
    Ok(manifests)
}
pub(super) fn canonical(path: &Path) -> Result<PathBuf> {
    fs::canonicalize(path)
        .change_context(Failure("could not resolve path"))
        .attach_with(|| path.display().to_string())
}
pub(super) fn parent(path: &Path) -> Result<&Path> {
    path.parent().ok_or_else(|| {
        Report::new(Failure("path has no parent directory")).attach(path.display().to_string())
    })
}

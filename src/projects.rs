use crate::{Failure, Result, engine, lookup::versions, manifest::Section, output::Phase};
use alloc::collections::{BTreeMap, BTreeSet};
use cargo::workspace::Dependency;
use cargo_config2::Config;
use cargo_lock::Lockfile;
use error_stack::{Report, ResultExt as _};
use semver::Version;
use std::{
    fs,
    path::{Path, PathBuf},
};
pub(super) struct Workspace {
    pub root_manifest: PathBuf,
    pub manifests: BTreeMap<PathBuf, Option<Member>>,
    pub config: Config,
}
pub(super) struct Member {
    pub msrv: Option<Version>,
    pub locked: Vec<cargo_lock::Dependency>,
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
    let mut workspaces = Vec::new();
    for dir in inputs {
        let path = canonical(&dir.join("Cargo.toml"))?;
        if !known_manifests.contains(&path) {
            let workspace = inspect(&path)?;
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
    let root_path = engine::run(parent(path)?, |context| {
        engine::result(
            cargo::workspace::find_workspace_root(path, context),
            "could not locate Cargo workspace root",
        )
    })
    .attach_with(|| path.display().to_string())?;
    let root_manifest = canonical(root_path.as_deref().unwrap_or(path))?;
    let root = parent(&root_manifest)?;
    let config = Config::load_with_cwd(root)
        .change_context(Failure("could not load Cargo configuration"))
        .attach_with(|| root.display().to_string())?;
    let manifests = engine::run(root, |context| {
        let workspace = engine::workspace(path, context)?;
        workspace_manifests(&workspace, &root_manifest)
    })?;
    Ok(Workspace {
        root_manifest,
        manifests,
        config,
    })
}
fn workspace_manifests(
    workspace: &cargo::workspace::Workspace<'_>,
    root_manifest: &Path,
) -> Result<BTreeMap<PathBuf, Option<Member>>> {
    let mut locked = load_lockfile(&workspace.lock_root().as_path_unlocked().join("Cargo.lock"))?;
    let mut manifests = BTreeMap::new();
    for package in workspace.members() {
        let msrv = package
            .rust_version()
            .map(|version| versions::rust_version(&version.to_string()))
            .transpose()?;
        let owner = locked.iter_mut().find(|entry| {
            entry.source.is_none()
                && entry.name.as_str() == package.name().as_str()
                && &entry.version == package.version()
        });
        let member = Member {
            msrv,
            locked: owner.map_or_default(|entry| core::mem::take(&mut entry.dependencies)),
            dependencies: package.dependencies().to_vec(),
        };
        manifests.insert(canonical(package.manifest_path())?, Some(member));
    }
    manifests.entry(root_manifest.to_owned()).or_insert(None);
    Ok(manifests)
}
fn load_lockfile(path: &Path) -> Result<Vec<cargo_lock::Package>> {
    let present = path
        .try_exists()
        .change_context(Failure("could not locate Cargo.lock"))
        .attach_with(|| path.display().to_string())?;
    if !present {
        return Ok(Vec::new());
    }
    let lockfile = Lockfile::load(path)
        .change_context(Failure("could not read Cargo.lock"))
        .attach_with(|| path.display().to_string())?;
    Ok(lockfile.packages)
}
pub(super) fn local_version(folder: &Path) -> Result<(String, Version)> {
    let path = canonical(&folder.join("Cargo.toml"))?;
    engine::run(folder, |context| {
        let source = engine::result(
            cargo::workspace::SourceId::for_manifest_path(&path),
            "could not identify path dependency",
        )?;
        let package = engine::result(
            cargo::ops::read_package(&path, source, context),
            "could not read path dependency",
        )?;
        Ok((package.name().to_string(), package.version().clone()))
    })
    .attach_with(|| path.display().to_string())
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

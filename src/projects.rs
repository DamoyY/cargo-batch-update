use crate::{Failure, Result};
use alloc::collections::{BTreeMap, BTreeSet};
use cargo_config2::Config;
use cargo_metadata::MetadataCommand;
use error_stack::{Report, ResultExt as _};
use semver::Version;
use std::{
    fs,
    path::{Path, PathBuf},
};
pub(super) struct Workspace {
    pub manifests: BTreeMap<PathBuf, Option<Version>>,
    pub config: Config,
}
pub(super) fn discover(dirs: Vec<PathBuf>, list: Option<&Path>) -> Result<Vec<Workspace>> {
    let mut known_manifests = BTreeSet::new();
    let mut workspaces = Vec::new();
    for dir in project_dirs(dirs, list)? {
        let path = canonical(&dir.join("Cargo.toml"))?;
        if known_manifests.contains(&path) {
            continue;
        }
        let workspace = inspect(&path)?;
        known_manifests.extend(workspace.manifests.keys().cloned());
        workspaces.push(workspace);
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
    let metadata = MetadataCommand::new()
        .manifest_path(path)
        .current_dir(parent(path)?)
        .no_deps()
        .exec()
        .change_context(Failure("cargo metadata failed"))
        .attach_with(|| path.display().to_string())?;
    let root = canonical(metadata.workspace_root.as_std_path())?;
    let config = Config::load_with_cwd(&root)
        .change_context(Failure("could not load Cargo configuration"))
        .attach_with(|| root.display().to_string())?;
    let members: BTreeSet<_> = metadata.workspace_members.into_iter().collect();
    let mut manifests = BTreeMap::new();
    for package in metadata.packages {
        if members.contains(&package.id) {
            let msrv = package
                .rust_version
                .map(|version| Version::new(version.major, version.minor, version.patch));
            manifests.insert(canonical(package.manifest_path.as_std_path())?, msrv);
        }
    }
    manifests
        .entry(canonical(&root.join("Cargo.toml"))?)
        .or_insert(None);
    Ok(Workspace { manifests, config })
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

use crate::{Failure, Result, output::Phase};
use alloc::collections::{BTreeMap, BTreeSet};
use cargo_config2::Config;
use cargo_lock::Lockfile;
use cargo_metadata::{DependencyKind, Metadata, MetadataCommand};
use error_stack::{Report, ResultExt as _};
use semver::Version;
use std::{
    fs,
    path::{Path, PathBuf},
};
pub(super) struct Workspace {
    pub manifests: BTreeMap<PathBuf, Option<Member>>,
    pub config: Config,
}
pub(super) struct Member {
    pub msrv: Option<Version>,
    pub locked: Vec<cargo_lock::Dependency>,
    pub dependencies: Vec<cargo_metadata::Dependency>,
}
impl Workspace {
    pub fn dependency_path<'workspace>(
        &'workspace self,
        member: Option<&'workspace Member>,
        key: &str,
        section: &str,
    ) -> Option<&'workspace Path> {
        let mut members = self.manifests.values().filter_map(Option::as_ref);
        if section == "workspace.dependencies" {
            members.find_map(|entry| entry.dependency_path(key, None))
        } else {
            member?.dependency_path(key, Some(section))
        }
    }
}
impl Member {
    fn dependency_path(&self, key: &str, section_filter: Option<&str>) -> Option<&Path> {
        self.dependencies.iter().find_map(|dependency| {
            if dependency.rename.as_deref().unwrap_or(&dependency.name) != key {
                return None;
            }
            if let Some(section) = section_filter {
                let table = match dependency.kind {
                    DependencyKind::Normal => "dependencies",
                    DependencyKind::Development => "dev-dependencies",
                    DependencyKind::Build => "build-dependencies",
                    DependencyKind::Unknown => return None,
                };
                let qualified = dependency.target.as_ref().map_or_else(
                    || table.to_owned(),
                    |target| format!("target.{:?}.{table}", target.to_string()),
                );
                if section != qualified {
                    return None;
                }
            }
            Some(dependency.path.as_deref()?.as_std_path())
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
    let metadata = metadata(path)?;
    let root = canonical(metadata.workspace_root.as_std_path())?;
    let config = Config::load_with_cwd(&root)
        .change_context(Failure("could not load Cargo configuration"))
        .attach_with(|| root.display().to_string())?;
    let mut locked = load_lockfile(&root)?;
    let members: BTreeSet<_> = metadata.workspace_members.into_iter().collect();
    let mut manifests = BTreeMap::new();
    for package in metadata.packages {
        if members.contains(&package.id) {
            let msrv = package
                .rust_version
                .map(|version| Version::new(version.major, version.minor, version.patch));
            let owner = locked.iter_mut().find(|entry| {
                entry.source.is_none()
                    && entry.name.as_str() == package.name.as_str()
                    && entry.version == package.version
            });
            let member = Member {
                msrv,
                locked: owner.map_or_default(|entry| core::mem::take(&mut entry.dependencies)),
                dependencies: package.dependencies,
            };
            manifests.insert(
                canonical(package.manifest_path.as_std_path())?,
                Some(member),
            );
        }
    }
    manifests
        .entry(canonical(&root.join("Cargo.toml"))?)
        .or_insert(None);
    Ok(Workspace { manifests, config })
}
fn load_lockfile(root: &Path) -> Result<Vec<cargo_lock::Package>> {
    let path = root.join("Cargo.lock");
    let present = path
        .try_exists()
        .change_context(Failure("could not locate Cargo.lock"))
        .attach_with(|| path.display().to_string())?;
    if !present {
        return Ok(Vec::new());
    }
    let lockfile = Lockfile::load(&path)
        .change_context(Failure("could not read Cargo.lock"))
        .attach_with(|| path.display().to_string())?;
    Ok(lockfile.packages)
}
pub(super) fn metadata(path: &Path) -> Result<Metadata> {
    MetadataCommand::new()
        .manifest_path(path)
        .current_dir(parent(path)?)
        .no_deps()
        .exec()
        .change_context(Failure("cargo metadata failed"))
        .attach_with(|| path.display().to_string())
}
pub(super) fn local_version(folder: &Path) -> Result<(String, Version)> {
    let path = canonical(&folder.join("Cargo.toml"))?;
    for package in metadata(&path)?.packages {
        let package_path = canonical(package.manifest_path.as_std_path())?;
        if package_path == path {
            let version = package.version.to_string();
            return Ok((
                package.name.to_string(),
                Version::parse(&version)
                    .change_context(Failure("invalid local package version"))
                    .attach(version)?,
            ));
        }
    }
    Err(Report::new(Failure("path dependency has no package")).attach(path.display().to_string()))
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

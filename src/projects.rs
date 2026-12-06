use crate::{Failure, Result, engine::Engine, manifest::Section};
use alloc::collections::BTreeMap;
use cargo::workspace::{Dependency, PackageId};
use error_stack::{Report, ResultExt as _};
use semver::Version;
use std::{
    fs,
    path::{Path, PathBuf},
};
mod discover;
mod inspect;
pub(super) use discover::discover;
pub(super) struct Workspace {
    pub engine: Engine,
    pub root_manifest: PathBuf,
    pub manifests: BTreeMap<PathBuf, ManifestInput>,
    pub lock_path: PathBuf,
    pub lock_destination: PathBuf,
    pub cargo_home: PathBuf,
}
pub(super) struct ManifestInput {
    pub contents: String,
    pub member: Option<Member>,
}
pub(super) struct Member {
    pub msrv: Option<Version>,
    pub id: PackageId,
    pub dependencies: Vec<Dependency>,
}
impl Workspace {
    pub fn dependency_path<'workspace>(
        &'workspace self,
        member: Option<&'workspace Member>,
        key: &str,
        section: &Section,
    ) -> Option<PathBuf> {
        let mut members = self
            .manifests
            .values()
            .filter_map(|manifest| manifest.member.as_ref());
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

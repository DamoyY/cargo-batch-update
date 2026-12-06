use crate::{
    Failure, Result, files,
    lookup::Package,
    output::{Output, Phase, Summary},
    projects::{Member, Workspace},
};
use alloc::collections::BTreeMap;
use cargo::workspace::Dependency;
use core::{fmt, ops::Range};
use error_stack::{Report, ResultExt as _};
use rayon::prelude::*;
use semver::{Version, VersionReq};
use std::path::Path;
use toml_edit::Item;
mod scan;
mod section;
pub(super) use section::Section;
pub(super) struct Inventory<'workspace> {
    pub workspace: &'workspace Workspace,
    pub manifests: BTreeMap<&'workspace Path, Manifest<'workspace>>,
}
impl Inventory<'_> {
    pub fn verify<F>(&self, include: F) -> Result<()>
    where
        F: Fn(&Path) -> bool + Sync,
    {
        self.manifests
            .par_iter()
            .filter(|entry| include(entry.1.path))
            .try_for_each(|(_, manifest)| files::verify(manifest.path, Some(manifest.contents)))
    }
}
pub(super) fn read<'workspace>(
    workspaces: &'workspace [Workspace],
    output: &Output,
    summary: &mut Summary,
) -> Vec<Inventory<'workspace>> {
    let total = workspaces
        .iter()
        .map(|workspace| workspace.manifests.len())
        .sum();
    let progress = Phase::start("Read", total, "manifest");
    let read: Vec<_> = workspaces
        .par_iter()
        .map(|workspace| {
            let engine = &workspace.engine;
            let manifests = engine.diagnose(
                workspace
                    .manifests
                    .par_iter()
                    .map(|(path, input)| {
                        let result = scan::read(path, input, workspace, engine.context());
                        progress
                            .completed(result)
                            .map(|manifest| (path.as_path(), manifest))
                    })
                    .collect(),
            )?;
            Ok(Inventory {
                workspace,
                manifests,
            })
        })
        .collect();
    drop(progress);
    workspaces
        .iter()
        .zip(read)
        .filter_map(|(workspace, result)| match result {
            Ok(inventory) => {
                summary.manifests += inventory.manifests.len();
                Some(inventory)
            }
            Err(error) => {
                summary.workspace_failed(output, &workspace.root_manifest, &error);
                None
            }
        })
        .collect()
}
pub(super) struct Manifest<'workspace> {
    pub path: &'workspace Path,
    pub contents: &'workspace str,
    pub declarations: Vec<Declaration>,
    pub member: Option<&'workspace Member>,
    pub inherited: BTreeMap<String, Vec<Section>>,
}
impl Manifest<'_> {
    pub fn inherits(&self, key: &str, dependency: &Dependency) -> bool {
        self.inherited
            .get(key)
            .is_some_and(|sections| sections.iter().any(|section| section.matches(dependency)))
    }
}
pub(super) struct Declaration {
    pub package: Package,
    pub key: String,
    pub section: Section,
    pub version: Option<Requirement>,
    pub msrv: Option<Version>,
}
impl fmt::Display for Declaration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}] {}", self.section, self.key)
    }
}
pub(super) struct Requirement {
    pub text: String,
    pub parsed: VersionReq,
    pub span: Range<usize>,
}
impl Requirement {
    fn parse(value: &Item) -> Result<Self> {
        let text = value
            .as_str()
            .ok_or_else(|| Report::new(Failure("dependency version must be a TOML string")))?;
        let parsed = VersionReq::parse(text)
            .change_context(Failure("invalid dependency version requirement"))
            .attach_with(|| text.to_owned())?;
        let span = value
            .span()
            .ok_or_else(|| Report::new(Failure("missing TOML value span")))?;
        Ok(Self {
            text: text.to_owned(),
            parsed,
            span,
        })
    }
}

use crate::{
    Failure, Result, engine, files,
    lookup::Package,
    output::Phase,
    projects::{self, Member, Workspace},
};
use alloc::collections::BTreeMap;
use cargo::workspace::Dependency;
use core::{fmt, ops::Range};
use error_stack::{Report, ResultExt as _};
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
    pub fn verify(&self) -> Result<()> {
        for manifest in self.manifests.values() {
            files::verify(manifest.path, Some(&manifest.contents))?;
        }
        self.workspace.lockfile.verify()
    }
}
pub(super) fn read(workspaces: &[Workspace]) -> Result<Vec<Inventory<'_>>> {
    let total = workspaces
        .iter()
        .map(|workspace| workspace.manifests.len())
        .sum();
    let progress = Phase::start("Read", total, "manifest");
    workspaces
        .iter()
        .map(|workspace| {
            let root = projects::parent(&workspace.root_manifest)?;
            let manifests = engine::run(root, |context| {
                workspace
                    .manifests
                    .iter()
                    .map(|(path, member)| {
                        let manifest = scan::read(path, member.as_ref(), workspace, context)?;
                        Ok((path.as_path(), progress.completed(manifest)))
                    })
                    .collect()
            })?;
            Ok(Inventory {
                workspace,
                manifests,
            })
        })
        .collect()
}
pub(super) struct Manifest<'workspace> {
    pub path: &'workspace Path,
    pub contents: String,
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

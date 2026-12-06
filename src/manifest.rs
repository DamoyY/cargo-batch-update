use crate::{
    Failure, Result,
    lookup::sources::Package,
    projects::{self, Member, Workspace},
};
use alloc::collections::BTreeSet;
use core::{fmt, ops::Range};
use error_stack::{Report, ResultExt as _};
use semver::{Version, VersionReq};
use std::{
    fs,
    path::{Path, PathBuf},
};
use toml_edit::{Document, Item, TableLike};
const TABLES: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];
pub(super) struct Manifest<'workspace> {
    pub path: PathBuf,
    pub contents: String,
    pub declarations: Vec<Declaration>,
    pub workspace: &'workspace Workspace,
    pub member: Option<&'workspace Member>,
    pub inherited: BTreeSet<String>,
}
impl Manifest<'_> {
    pub const fn offline(&self) -> bool {
        matches!(self.workspace.config.net.offline, Some(true))
    }
}
pub(super) struct Declaration {
    pub package: Package,
    pub key: String,
    pub section: String,
    pub version: Option<Requirement>,
    pub msrv: Option<Version>,
    pub shared: Option<String>,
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
struct Scanner<'workspace> {
    workspace: &'workspace Workspace,
    folder: &'workspace Path,
    member: Option<&'workspace Member>,
    declarations: Vec<Declaration>,
    inherited: BTreeSet<String>,
}
pub(super) fn read<'workspace>(
    path: &'workspace Path,
    member: Option<&'workspace Member>,
    workspace: &'workspace Workspace,
) -> Result<Manifest<'workspace>> {
    let contents = fs::read_to_string(path)
        .change_context(Failure("could not read Cargo.toml"))
        .attach_with(|| path.display().to_string())?;
    let document = Document::parse(contents.as_str())
        .change_context(Failure("could not parse Cargo.toml"))
        .attach_with(|| path.display().to_string())?;
    let folder = projects::parent(path)?;
    let mut scanner = Scanner {
        workspace,
        folder,
        member,
        declarations: Vec::new(),
        inherited: BTreeSet::new(),
    };
    let msrv = member.and_then(|entry| entry.msrv.as_ref());
    scanner.dependency_tables(document.as_table(), "", msrv)?;
    if let Some(targets) = document.get("target").and_then(Item::as_table_like) {
        for (target, item) in targets.iter() {
            if let Some(table) = item.as_table_like() {
                scanner.dependency_tables(table, &format!("target.{target:?}."), msrv)?;
            }
        }
    }
    if let Some(shared) = document
        .get("workspace")
        .and_then(|item| item.get("dependencies"))
        .and_then(Item::as_table_like)
    {
        let minimum_msrv = workspace
            .manifests
            .values()
            .filter_map(Option::as_ref)
            .filter_map(|entry| entry.msrv.as_ref())
            .min();
        scanner.table(shared, "workspace.dependencies", minimum_msrv)?;
    }
    if let Some(patches) = document.get("patch").and_then(Item::as_table_like) {
        for (source, item) in patches.iter() {
            if let Some(table) = item.as_table_like() {
                scanner.table(table, &format!("patch.{source}"), msrv)?;
            }
        }
    }
    Ok(Manifest {
        path: path.to_owned(),
        contents,
        declarations: scanner.declarations,
        workspace,
        member,
        inherited: scanner.inherited,
    })
}
impl Scanner<'_> {
    fn dependency_tables(
        &mut self,
        owner: &dyn TableLike,
        prefix: &str,
        msrv: Option<&Version>,
    ) -> Result<()> {
        for name in TABLES {
            if let Some(table) = owner.get(name).and_then(Item::as_table_like) {
                self.table(table, &format!("{prefix}{name}"), msrv)?;
            }
        }
        Ok(())
    }
    fn table(
        &mut self,
        table: &dyn TableLike,
        section: &str,
        msrv: Option<&Version>,
    ) -> Result<()> {
        for (key, item) in table.iter() {
            if item.get("workspace").and_then(Item::as_bool) == Some(true) {
                self.inherited.insert(key.to_owned());
                continue;
            }
            let declaration = self.declaration(key, item, section, msrv).attach_with(|| {
                format!(
                    "{} [{section}] {key}",
                    self.folder.join("Cargo.toml").display()
                )
            })?;
            self.declarations.push(declaration);
        }
        Ok(())
    }
    fn declaration(
        &self,
        key: &str,
        item: &Item,
        section: &str,
        msrv: Option<&Version>,
    ) -> Result<Declaration> {
        let value = if item.is_str() {
            Some(item)
        } else {
            item.get("version")
        };
        let version = value.map(Requirement::parse).transpose()?;
        let shared = section == "workspace.dependencies";
        let resolved_path = if item.get("base").is_some() {
            self.workspace.dependency_path(self.member, key, section)
        } else {
            None
        };
        let package = Package::new(
            key,
            item,
            self.folder,
            resolved_path,
            &self.workspace.config,
        )?;
        Ok(Declaration {
            package,
            key: key.to_owned(),
            section: section.to_owned(),
            version,
            msrv: msrv.cloned(),
            shared: shared.then(|| key.to_owned()),
        })
    }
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

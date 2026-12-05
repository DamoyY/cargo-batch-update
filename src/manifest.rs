use crate::{
    Failure, Result,
    projects::{self, Workspace},
    sources::Package,
};
use core::ops::Range;
use error_stack::{Report, ResultExt as _};
use semver::{Version, VersionReq};
use std::{
    fs,
    path::{Path, PathBuf},
};
use toml_edit::{Document, Item, TableLike};
const TABLES: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];
pub(super) struct Manifest {
    pub path: PathBuf,
    pub contents: String,
    pub declarations: Vec<Declaration>,
}
pub(super) struct Declaration {
    pub package: Package,
    pub label: String,
    pub existing: String,
    pub requirement: VersionReq,
    pub span: Range<usize>,
    pub msrv: Option<Version>,
    pub offline: bool,
}
struct Scanner<'workspace> {
    workspace: &'workspace Workspace,
    folder: &'workspace Path,
    declarations: Vec<Declaration>,
}
pub(super) fn read(path: &Path, msrv: Option<&Version>, workspace: &Workspace) -> Result<Manifest> {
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
        declarations: Vec::new(),
    };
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
            .min();
        scanner.table(shared, "workspace.dependencies", minimum_msrv)?;
    }
    Ok(Manifest {
        path: path.to_owned(),
        contents,
        declarations: scanner.declarations,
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
            let Some(version) = version_item(item) else {
                continue;
            };
            let label = format!("[{section}] {key}");
            let declaration = self
                .declaration(key, item, version, label, msrv)
                .attach_with(|| {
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
        version: &Item,
        label: String,
        msrv: Option<&Version>,
    ) -> Result<Declaration> {
        let existing = version
            .as_str()
            .ok_or_else(|| Report::new(Failure("dependency version must be a TOML string")))?;
        let requirement = VersionReq::parse(existing)
            .change_context(Failure("invalid dependency version requirement"))
            .attach_with(|| existing.to_owned())?;
        let span = version
            .span()
            .ok_or_else(|| Report::new(Failure("missing TOML value span")))?;
        let package = Package::new(key, item, self.folder, &self.workspace.config)?;
        let offline = self.workspace.config.net.offline == Some(true);
        Ok(Declaration {
            package,
            label,
            existing: existing.to_owned(),
            requirement,
            span,
            msrv: msrv.cloned(),
            offline,
        })
    }
}
fn version_item(item: &Item) -> Option<&Item> {
    if item.is_str() {
        Some(item)
    } else {
        item.get("version")
    }
}

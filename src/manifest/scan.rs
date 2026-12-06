use super::{Declaration, Manifest, Requirement, Section};
use crate::{
    Failure, Result,
    lookup::Package,
    projects::{self, Member, Workspace},
};
use alloc::collections::BTreeMap;
use cargo::GlobalContext;
use cargo_platform::Platform;
use error_stack::ResultExt as _;
use semver::Version;
use std::{fs, path::Path};
use toml_edit::{Document, Item, TableLike};
const TABLES: [&str; 3] = ["dependencies", "dev-dependencies", "build-dependencies"];
struct Scanner<'workspace, 'context> {
    workspace: &'workspace Workspace,
    folder: &'workspace Path,
    member: Option<&'workspace Member>,
    context: &'context GlobalContext,
    declarations: Vec<Declaration>,
    inherited: BTreeMap<String, Vec<Section>>,
}
pub(crate) fn read<'workspace>(
    path: &'workspace Path,
    member: Option<&'workspace Member>,
    workspace: &'workspace Workspace,
    context: &GlobalContext,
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
        context,
        declarations: Vec::new(),
        inherited: BTreeMap::new(),
    };
    let msrv = member.and_then(|entry| entry.msrv.as_ref());
    scanner.dependency_tables(document.as_table(), None, msrv)?;
    if let Some(targets) = document.get("target").and_then(Item::as_table_like) {
        for (target, item) in targets.iter() {
            if let Some(table) = item.as_table_like() {
                let platform = target
                    .parse()
                    .change_context(Failure("invalid dependency target"))
                    .attach_with(|| target.to_owned())?;
                scanner.dependency_tables(table, Some(&platform), msrv)?;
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
        scanner.table(shared, &Section::Workspace, minimum_msrv)?;
    }
    if path == workspace.root_manifest
        && let Some(patches) = document.get("patch").and_then(Item::as_table_like)
    {
        for (source, item) in patches.iter() {
            if let Some(table) = item.as_table_like() {
                scanner.table(table, &Section::Patch(source.to_owned()), msrv)?;
            }
        }
    }
    Ok(Manifest {
        path,
        contents,
        declarations: scanner.declarations,
        member,
        inherited: scanner.inherited,
    })
}
impl Scanner<'_, '_> {
    fn dependency_tables(
        &mut self,
        owner: &dyn TableLike,
        target: Option<&Platform>,
        msrv: Option<&Version>,
    ) -> Result<()> {
        for table in TABLES {
            if let Some(entries) = owner.get(table).and_then(Item::as_table_like) {
                let section = Section::Package {
                    table,
                    target: target.cloned(),
                };
                self.table(entries, &section, msrv)?;
            }
        }
        Ok(())
    }
    fn table(
        &mut self,
        table: &dyn TableLike,
        section: &Section,
        msrv: Option<&Version>,
    ) -> Result<()> {
        for (key, item) in table.iter() {
            if item.get("workspace").and_then(Item::as_bool) == Some(true) {
                self.inherited
                    .entry(key.to_owned())
                    .or_default()
                    .push(section.clone());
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
        section: &Section,
        msrv: Option<&Version>,
    ) -> Result<Declaration> {
        let value = if item.is_str() {
            Some(item)
        } else {
            item.get("version")
        };
        let version = value.map(Requirement::parse).transpose()?;
        let resolved_path = if item.get("base").is_some() {
            self.workspace.dependency_path(self.member, key, section)
        } else {
            None
        };
        let package = Package::new(
            key,
            item,
            self.folder,
            resolved_path.as_deref(),
            self.context,
        )?;
        Ok(Declaration {
            package,
            key: key.to_owned(),
            section: section.clone(),
            version,
            msrv: msrv.cloned(),
        })
    }
}

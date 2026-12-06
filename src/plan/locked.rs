use super::write::FileEdit;
use crate::{Failure, Result, engine, files::Snapshot, output::Output, projects::Workspace};
use alloc::collections::{BTreeMap, BTreeSet};
use cargo::{
    ops,
    resolver::Resolve,
    workspace::{SourceId, Workspace as CargoWorkspace},
};
use console::style;
use error_stack::Report;
use std::path::PathBuf;
pub(super) struct Previous {
    pub snapshot: Snapshot,
    pub resolved: Option<Resolve>,
}
impl Previous {
    pub fn read(workspace: &Workspace, native: &CargoWorkspace<'_>) -> Result<Self> {
        let engine = &workspace.engine;
        engine.diagnose((|| {
            let path = native.lock_root().as_path_unlocked().join("Cargo.lock");
            if path != workspace.lock_path {
                return Err(
                    Report::new(Failure("Cargo lockfile path changed")).attach(format!(
                        "{} → {}",
                        workspace.lock_path.display(),
                        path.display()
                    )),
                );
            }
            let snapshot = Snapshot::read(path)?;
            let resolved = engine::result(
                ops::load_pkg_lockfile(native),
                "could not load Cargo resolution",
            )?;
            snapshot.verify()?;
            Ok(Self { snapshot, resolved })
        })())
    }
}
pub(super) struct LockEdit {
    file: FileEdit,
    changes: Vec<Change>,
}
struct Change {
    name: String,
    source: SourceId,
    before: String,
    after: String,
}
type Versions = BTreeMap<(String, SourceId), BTreeSet<String>>;
impl LockEdit {
    pub const fn file(&self) -> &FileEdit {
        &self.file
    }
    pub fn new(
        path: PathBuf,
        previous: Option<String>,
        contents: String,
        resolved: Option<&Resolve>,
        next: &Resolve,
    ) -> Self {
        let mut before = resolved.map_or_else(BTreeMap::new, versions);
        let mut changes = Vec::new();
        for ((name, source), versions) in versions(next) {
            let old = before.remove(&(name.clone(), source)).unwrap_or_default();
            if old != versions {
                changes.push(Change {
                    name,
                    source,
                    before: display(old.difference(&versions)),
                    after: display(versions.difference(&old)),
                });
            }
        }
        for ((name, source), versions) in before {
            changes.push(Change {
                name,
                source,
                before: display(versions.iter()),
                after: "—".to_owned(),
            });
        }
        changes.sort_unstable_by(|left, right| {
            (&left.name, left.source).cmp(&(&right.name, right.source))
        });
        Self {
            file: FileEdit {
                path,
                previous,
                contents,
            },
            changes,
        }
    }
    pub fn print(&self, output: &Output) {
        println!("{}", style(output.path(&self.file.path)).bold());
        if self.changes.is_empty() {
            println!(
                "  {}",
                if self.file.previous.is_some() {
                    "Updated resolution"
                } else {
                    "New lockfile"
                }
            );
        }
        for change in &self.changes {
            let source = if change.source.is_crates_io() {
                String::new()
            } else {
                format!("  {}", style(change.source).dim())
            };
            println!(
                "  {}  {} → {}{source}",
                change.name,
                change.before,
                style(&change.after).green()
            );
        }
        println!();
    }
}
fn versions(resolve: &Resolve) -> Versions {
    let mut versions = Versions::new();
    for package in resolve.iter() {
        let source = package.source_id();
        if source.is_path() {
            continue;
        }
        let version = source.precise_git_fragment().map_or_else(
            || package.version().to_string(),
            |revision| format!("{} ({revision})", package.version()),
        );
        versions
            .entry((package.name().to_string(), source.without_precise()))
            .or_default()
            .insert(version);
    }
    versions
}
fn display<'version>(versions: impl Iterator<Item = &'version String>) -> String {
    let values = versions.map(String::as_str).collect::<Vec<_>>();
    if values.is_empty() {
        "—".to_owned()
    } else {
        values.join(", ")
    }
}

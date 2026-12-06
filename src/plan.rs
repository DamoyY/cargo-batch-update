use crate::{
    Failure, Result,
    files::{self, Snapshot},
    manifest::{Declaration, Inventory, Manifest, Requirement},
    output::{Output, Phase, Summary},
};
use alloc::collections::BTreeMap;
use error_stack::Report;
use rayon::prelude::*;
use std::path::Path;
mod check;
mod locked;
mod patches;
mod resolve;
mod schedule;
mod status;
mod work;
mod write;
struct ManifestEdits<'manifest, 'workspace> {
    manifest: &'manifest Manifest<'workspace>,
    edits: Vec<Edit<'manifest>>,
}
struct WorkspaceEdits<'plan, 'workspace> {
    inventory: &'plan Inventory<'workspace>,
    manifests: BTreeMap<&'workspace Path, ManifestEdits<'plan, 'workspace>>,
}
pub(super) struct Edit<'manifest> {
    pub declaration: &'manifest Declaration,
    pub requirement: &'manifest Requirement,
    pub replacement: String,
}
struct Upgrade<'plan, 'workspace> {
    edits: WorkspaceEdits<'plan, 'workspace>,
    lock: Option<locked::LockEdit>,
    snapshot: Snapshot,
}
impl Upgrade<'_, '_> {
    fn file_count(&self) -> usize {
        self.edits.manifests.len() + usize::from(self.lock.is_some())
    }
    fn apply(&self) -> Result<()> {
        let inventory = self.edits.inventory;
        let (manifests, verified) = rayon::join(
            || {
                self.edits
                    .manifests
                    .par_iter()
                    .map(|(_, edit)| {
                        write::manifest_edit(edit.manifest, &edit.edits)
                            .map(|contents| (edit.manifest, contents))
                    })
                    .collect::<Result<Vec<_>>>()
            },
            || {
                inventory.verify(|path| !self.edits.manifests.contains_key(path))?;
                if self.lock.is_none() {
                    self.snapshot.verify()?;
                }
                let destination = files::destination(&self.snapshot.path)?;
                if destination != inventory.workspace.lock_destination {
                    return Err(Report::new(Failure("Cargo lockfile destination changed"))
                        .attach(self.snapshot.path.display().to_string()));
                }
                Ok(())
            },
        );
        verified?;
        let manifest_files = manifests?;
        let files = manifest_files
            .iter()
            .map(|entry| write::FileEdit {
                path: entry.0.path,
                previous: Some(entry.0.contents),
                contents: &entry.1,
            })
            .chain(self.lock.iter().map(|lock| lock.file(&self.snapshot)))
            .collect::<Vec<_>>();
        write::apply(&files)
    }
    fn print(&self, output: &Output, summary: &mut Summary) {
        for change in self.edits.manifests.values() {
            output.changes(change.manifest.path, &change.edits);
            summary.changes += change.edits.len();
        }
        if let Some(lock) = self.lock.as_ref() {
            lock.print(&self.snapshot, output);
            summary.changed_lockfiles += 1;
        }
        summary.changed_files += self.edits.manifests.len();
        summary.completed_workspaces += 1;
    }
}
pub(super) fn execute(
    inventories: &[Inventory<'_>],
    dry_run: bool,
    incompatible: bool,
    output: &Output,
    summary: &mut Summary,
) {
    status::warn_on_mismatch(
        inventories
            .iter()
            .flat_map(|inventory| inventory.manifests.values()),
        output,
    );
    let upgrades = schedule::plan(inventories, incompatible, output, summary);
    if dry_run {
        for upgrade in upgrades {
            upgrade.print(output, summary);
        }
        return;
    }
    let writing = Phase::start(
        "Write",
        upgrades.iter().map(Upgrade::file_count).sum(),
        "file",
    );
    let applied: Vec<_> = upgrades
        .par_iter()
        .map(|upgrade| {
            let result = upgrade.apply();
            writing.advance_by(upgrade.file_count());
            result
        })
        .collect();
    drop(writing);
    for (upgrade, result) in upgrades.into_iter().zip(applied) {
        match result {
            Ok(()) => upgrade.print(output, summary),
            Err(error) => {
                let root = &upgrade.edits.inventory.workspace.root_manifest;
                summary.workspace_failed(output, root, &error);
            }
        }
    }
}

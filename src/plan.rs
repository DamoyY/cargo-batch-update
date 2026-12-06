use crate::{
    Result, lookup,
    manifest::{Declaration, Inventory, Manifest, Requirement},
    output::{Output, Phase, Summary},
};
use alloc::collections::BTreeMap;
use error_stack::ResultExt as _;
use std::path::Path;
use std::process::ExitCode;
mod check;
mod locked;
mod patches;
mod resolve;
mod status;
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
pub(super) fn execute(
    inventories: &[Inventory<'_>],
    dry_run: bool,
    incompatible: bool,
    output: &Output,
) -> Result<ExitCode> {
    status::warn_on_mismatch(
        inventories
            .iter()
            .flat_map(|inventory| inventory.manifests.values()),
        output,
    );
    let results = lookup::fetch(inventories)?;
    let mut summary = Summary {
        manifests: inventories
            .iter()
            .map(|inventory| inventory.manifests.len())
            .sum(),
        lookups: results.iter().map(|entry| entry.checks.len()).sum(),
        ..Summary::default()
    };
    let workspaces = check::all(&results, incompatible, output, &mut summary);
    if summary.failed != 0 {
        summary.print("Blocked");
        return Ok(ExitCode::FAILURE);
    }
    let locking = Phase::start("Lock", workspaces.len(), "workspace");
    let mut lockfiles = Vec::new();
    for (workspace, result) in workspaces.iter().zip(results) {
        let path = &workspace.inventory.workspace.root_manifest;
        let lock_edit = resolve::plan(workspace, result.sources)
            .attach_with(|| output.path(path).to_string())?;
        if let Some(lockfile) = lock_edit {
            lockfiles.push(lockfile);
        }
        locking.advance();
    }
    drop(locking);
    let edits: Vec<_> = workspaces
        .iter()
        .flat_map(|workspace| workspace.manifests.values())
        .collect();
    if !dry_run {
        let manifest_files = edits
            .iter()
            .map(|edit| write::manifest_edit(edit.manifest, &edit.edits))
            .collect::<Result<Vec<_>>>()?;
        let files = manifest_files
            .iter()
            .chain(lockfiles.iter().map(locked::LockEdit::file))
            .collect::<Vec<_>>();
        for inventory in inventories {
            inventory.verify()?;
        }
        let writing = Phase::start("Write", files.len(), "file");
        write::apply(&files, &|| writing.advance())?;
    }
    for change in &edits {
        output.changes(change.manifest.path, &change.edits);
        summary.changes += change.edits.len();
    }
    for lockfile in &lockfiles {
        lockfile.print(output);
    }
    summary.changed_files = edits.len();
    summary.changed_lockfiles = lockfiles.len();
    let state = if dry_run {
        "Dry run"
    } else if edits.is_empty() && lockfiles.is_empty() {
        "No changes"
    } else {
        "Updated"
    };
    summary.print(state);
    Ok(ExitCode::SUCCESS)
}

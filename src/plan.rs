use crate::{
    Result, lookup,
    manifest::{Declaration, Manifest, Requirement},
    output::{self, Output, Phase, Summary},
    projects::Workspace,
};
use error_stack::ResultExt as _;
use std::process::ExitCode;
mod locked;
mod patches;
mod resolve;
mod status;
mod write;
struct ManifestEdits<'manifest, 'workspace> {
    manifest: &'manifest Manifest<'workspace>,
    edits: Vec<Edit<'manifest>>,
}
pub(super) struct Edit<'manifest> {
    pub declaration: &'manifest Declaration,
    pub requirement: &'manifest Requirement,
    pub replacement: String,
}
pub(super) fn execute(
    workspaces: &[Workspace],
    manifests: &[Manifest<'_>],
    dry_run: bool,
    incompatible: bool,
    output: &Output,
) -> Result<ExitCode> {
    status::warn_on_mismatch(manifests, output);
    let results = lookup::fetch(manifests);
    for (target, error) in results.failures() {
        output::failure(Some(format_args!("{target}")), error);
    }
    let mut summary = Summary {
        manifests: manifests.len(),
        lookups: results.len(),
        ..Summary::default()
    };
    let edits = check(manifests, &results, incompatible, output, &mut summary);
    if summary.failed != 0 {
        summary.print("Blocked");
        return Ok(ExitCode::FAILURE);
    }
    let locking = Phase::start("Lock", workspaces.len(), "workspace");
    let mut lockfiles = Vec::new();
    for workspace in workspaces {
        let members = manifests
            .iter()
            .filter(|manifest| core::ptr::eq(manifest.workspace, workspace))
            .collect::<Vec<_>>();
        let changes = edits
            .iter()
            .filter(|edit| core::ptr::eq(edit.manifest.workspace, workspace))
            .collect::<Vec<_>>();
        let lock_edit = resolve::plan(workspace, &members, &changes)
            .attach_with(|| output.path(&workspace.root_manifest).to_string())?;
        if let Some(lockfile) = lock_edit {
            lockfiles.push(lockfile);
        }
        locking.advance();
    }
    drop(locking);
    if !dry_run {
        let manifest_files = edits
            .iter()
            .map(|edit| write::manifest_edit(edit.manifest, &edit.edits))
            .collect::<Result<Vec<_>>>()?;
        let files = manifest_files
            .iter()
            .chain(lockfiles.iter().map(locked::LockEdit::file))
            .collect::<Vec<_>>();
        for manifest in manifests {
            write::verify(&manifest.path, Some(&manifest.contents))?;
        }
        let writing = Phase::start("Write", files.len(), "file");
        write::apply(&files, &|| writing.advance())?;
    }
    for change in &edits {
        output.changes(&change.manifest.path, &change.edits);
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
fn check<'manifest, 'workspace>(
    manifests: &'manifest [Manifest<'workspace>],
    results: &lookup::Results<'manifest>,
    incompatible: bool,
    output: &Output,
    summary: &mut Summary,
) -> Vec<ManifestEdits<'manifest, 'workspace>> {
    let total = manifests.iter().map(|file| file.declarations.len()).sum();
    let progress = Phase::start("Check", total, "declaration");
    let mut plan = Vec::new();
    for manifest in manifests {
        let mut edits = Vec::new();
        let mut notes = Vec::new();
        let mut errors = Vec::new();
        for declaration in &manifest.declarations {
            #[expect(
                clippy::pattern_type_mismatch,
                reason = "Multiple declarations can share the same lookup result"
            )]
            match results.get(&declaration.package, manifest.offline()) {
                Some(Ok(observation)) => {
                    match status::inspect(
                        manifest,
                        declaration,
                        manifests,
                        observation,
                        incompatible,
                    ) {
                        Ok((note, candidate)) => {
                            summary.checked += 1;
                            if output.verbose() {
                                notes.push((declaration, note));
                            }
                            if let Some((replacement, requirement)) =
                                candidate.zip(declaration.version.as_ref())
                            {
                                edits.push(Edit {
                                    declaration,
                                    requirement,
                                    replacement,
                                });
                            }
                        }
                        Err(error) => {
                            summary.failed += 1;
                            errors.push((declaration, error));
                        }
                    }
                }
                Some(Err(_)) => {
                    summary.failed += 1;
                    if output.verbose() {
                        notes.push((declaration, "lookup failed".to_owned()));
                    }
                }
                None => {
                    summary.skipped += 1;
                    if output.verbose() {
                        notes.push((declaration, "offline".to_owned()));
                    }
                }
            }
            progress.advance();
        }
        if !notes.is_empty() || !errors.is_empty() {
            progress.suspend(|| {
                output.details(&manifest.path, &notes);
                for (declaration, error) in errors {
                    output::failure(
                        Some(format_args!(
                            "{}  {declaration}",
                            output.path(&manifest.path)
                        )),
                        &error,
                    );
                }
            });
        }
        if !edits.is_empty() {
            plan.push(ManifestEdits { manifest, edits });
        }
    }
    plan
}

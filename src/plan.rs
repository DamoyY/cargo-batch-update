use crate::{
    Result, lookup,
    manifest::{Declaration, Manifest, Requirement},
    output::{self, Output, Phase, Summary},
};
use std::process::ExitCode;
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
    let plan = check(manifests, &results, incompatible, output, &mut summary);
    let blocked = summary.failed != 0 && !dry_run;
    let mut applied = 0;
    let write_result: Result<()> = if dry_run || blocked {
        Ok(())
    } else {
        let progress = Phase::start("Write", plan.len(), "manifest");
        plan.iter().try_for_each(|change| {
            write::apply(change.manifest, &change.edits)?;
            applied += 1;
            progress.advance();
            Ok(())
        })
    };
    let shown = if dry_run { plan.len() } else { applied };
    for change in plan.into_iter().take(shown) {
        output.changes(&change.manifest.path, &change.edits);
        summary.changes += change.edits.len();
    }
    summary.changed_files = shown;
    let state = if dry_run {
        "Dry run"
    } else if blocked {
        "Blocked"
    } else if write_result.is_err() {
        if applied == 0 {
            "Write failed"
        } else {
            "Partial"
        }
    } else if applied == 0 {
        "No changes"
    } else {
        "Updated"
    };
    summary.print(state);
    write_result?;
    Ok(if summary.failed == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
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

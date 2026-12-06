use crate::{
    Failure, Result, lookup,
    manifest::{Declaration, Manifest, Requirement},
    sources::Package,
};
use alloc::collections::BTreeMap;
use error_stack::Report;
mod status;
mod write;
struct Usage<'manifest, 'workspace> {
    manifest: &'manifest Manifest<'workspace>,
    declaration: &'manifest Declaration,
    requirement: &'manifest Requirement,
}
struct Edit<'manifest> {
    declaration: &'manifest Declaration,
    requirement: &'manifest Requirement,
    replacement: String,
}
pub(super) fn execute(manifests: &[Manifest<'_>], dry_run: bool, incompatible: bool) -> Result<()> {
    warn_on_mismatch(manifests);
    let results = lookup::fetch(manifests)?;
    let (registries, repositories, paths) = results.counts();
    let mut checked = 0_usize;
    let mut skipped = 0_usize;
    let mut failed = 0_usize;
    let mut plan = Vec::new();
    for manifest in manifests {
        let mut edits = Vec::new();
        for declaration in &manifest.declarations {
            let Some(snapshot) = results.get(&declaration.package, manifest.offline()) else {
                println!(
                    "Skipped {} {} (Cargo offline mode)",
                    manifest.path.display(),
                    declaration.label
                );
                skipped += 1;
                continue;
            };
            #[expect(
                clippy::pattern_type_mismatch,
                reason = "Multiple declarations can share the same lookup result"
            )]
            let result = match snapshot {
                Ok(observation) => {
                    status::inspect(manifest, declaration, manifests, observation, incompatible)
                }
                Err(error) => Err(Report::new(Failure("dependency source lookup failed"))
                    .attach(format!("{}: {error:?}", declaration.package.source))),
            };
            match result {
                Ok(candidate) => {
                    checked += 1;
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
                    eprintln!(
                        "error: {} {}: {error:?}",
                        manifest.path.display(),
                        declaration.label
                    );
                    failed += 1;
                }
            }
        }
        if !edits.is_empty() {
            plan.push((manifest, edits));
        }
    }
    println!(
        "Checked {checked} declarations across {} manifests ({registries} registry queries, {repositories} Git repositories, {paths} local paths, {skipped} offline, {failed} failed).",
        manifests.len()
    );
    if failed != 0 && !dry_run {
        return Err(Report::new(Failure(
            "some dependency checks failed; upgrade plan not applied",
        )));
    }
    let action = if dry_run { "Would update" } else { "Updated" };
    let mut updated = 0_usize;
    let changed = plan.len();
    for (manifest, edits) in plan {
        if !dry_run {
            apply(manifest, &edits)?;
        }
        updated += edits.len();
        for edit in edits {
            println!(
                "{action} {} {}: {} -> {}",
                manifest.path.display(),
                edit.declaration.label,
                edit.requirement.text,
                edit.replacement
            );
        }
    }
    println!(
        "{action} {updated} declarations in {changed} of {} manifests ({registries} unique registry queries).",
        manifests.len(),
    );
    if failed != 0 {
        return Err(Report::new(Failure("some dependency checks failed")));
    }
    Ok(())
}
fn warn_on_mismatch(manifests: &[Manifest<'_>]) {
    let mut packages: BTreeMap<&Package, Vec<Usage<'_, '_>>> = BTreeMap::new();
    for manifest in manifests {
        for declaration in &manifest.declarations {
            if let Some(requirement) = declaration.version.as_ref() {
                packages
                    .entry(&declaration.package)
                    .or_default()
                    .push(Usage {
                        manifest,
                        declaration,
                        requirement,
                    });
            }
        }
    }
    for (package, usages) in packages {
        let Some((first, rest)) = usages.split_first() else {
            continue;
        };
        if !rest
            .iter()
            .any(|usage| usage.requirement.parsed != first.requirement.parsed)
        {
            continue;
        }
        eprintln!(
            "warning: inconsistent version requirements for {} ({})",
            package.name, package.source
        );
        for usage in usages {
            eprintln!(
                "  {} {} = {:?}",
                usage.manifest.path.display(),
                usage.declaration.label,
                usage.requirement.text
            );
        }
    }
}
fn apply(manifest: &Manifest<'_>, edits: &[Edit<'_>]) -> Result<()> {
    let mut contents = manifest.contents.clone();
    let mut reverse_order: Vec<_> = edits.iter().collect();
    reverse_order.sort_unstable_by_key(|edit| core::cmp::Reverse(edit.requirement.span.start));
    for edit in reverse_order {
        let span = &edit.requirement.span;
        let original = manifest.contents.get(span.clone()).ok_or_else(|| {
            Report::new(Failure("invalid TOML value span")).attach(format!(
                "{} {}",
                manifest.path.display(),
                edit.declaration.label
            ))
        })?;
        let quote = if original.starts_with('\'') {
            '\''
        } else {
            '"'
        };
        contents.replace_range(span.clone(), &format!("{quote}{}{quote}", edit.replacement));
    }
    write::replace(&manifest.path, &manifest.contents, &contents)
}

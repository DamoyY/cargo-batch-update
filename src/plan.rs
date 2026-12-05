use crate::{
    Failure, Result, index,
    manifest::{Declaration, Manifest},
    sources::{Package, Source},
    versions, write,
};
use alloc::collections::BTreeMap;
use error_stack::Report;
struct Usage<'manifest> {
    manifest: &'manifest Manifest,
    declaration: &'manifest Declaration,
}
struct Edit<'manifest> {
    declaration: &'manifest Declaration,
    replacement: String,
}
pub(super) fn execute(manifests: &[Manifest], dry_run: bool, incompatible: bool) -> Result<()> {
    let mut packages: BTreeMap<&Package, Vec<Usage<'_>>> = BTreeMap::new();
    for manifest in manifests {
        for declaration in &manifest.declarations {
            packages
                .entry(&declaration.package)
                .or_default()
                .push(Usage {
                    manifest,
                    declaration,
                });
        }
    }
    for (&package, usages) in &packages {
        warn_on_mismatch(package, usages);
    }
    let requests: Vec<_> = packages
        .iter()
        .filter_map(|(&package, usages)| request(package, usages))
        .collect();
    let releases = index::fetch(&requests)?;
    let action = if dry_run { "Would update" } else { "Updated" };
    let mut updated = 0;
    let mut changed_files = 0_usize;
    for manifest in manifests {
        let edits: Vec<_> = manifest
            .declarations
            .iter()
            .filter(|declaration| !declaration.offline)
            .filter_map(|declaration| {
                let available = releases.get(&declaration.package)?;
                let replacement = versions::upgrade(declaration, available, incompatible)?;
                Some(Edit {
                    declaration,
                    replacement,
                })
            })
            .collect();
        if edits.is_empty() {
            continue;
        }
        if !dry_run {
            apply(manifest, &edits)?;
        }
        for edit in &edits {
            println!(
                "{action} {} {}: {} -> {}",
                manifest.path.display(),
                edit.declaration.label,
                edit.declaration.existing,
                edit.replacement
            );
        }
        updated += edits.len();
        changed_files += 1;
    }
    println!(
        "{action} {updated} declarations in {changed_files} of {} manifests ({} unique registry queries).",
        manifests.len(),
        requests.len()
    );
    Ok(())
}
fn warn_on_mismatch(package: &Package, usages: &[Usage<'_>]) {
    if let Some((first, rest)) = usages.split_first()
        && rest
            .iter()
            .any(|usage| usage.declaration.requirement != first.declaration.requirement)
    {
        eprintln!(
            "warning: inconsistent version requirements for {} ({})",
            package.name, package.source
        );
        for usage in usages {
            eprintln!(
                "  {} {} = {:?}",
                usage.manifest.path.display(),
                usage.declaration.label,
                usage.declaration.existing
            );
        }
    }
}
fn request<'package>(
    package: &'package Package,
    usages: &[Usage<'_>],
) -> Option<(&'package Package, &'package reqwest::Url)> {
    let mut eligible = usages
        .iter()
        .filter(|usage| versions::comparator(&usage.declaration.requirement).is_some());
    if eligible.clone().any(|usage| usage.declaration.offline)
        && matches!(package.source, Source::Sparse(_))
    {
        eprintln!("warning: skipping offline declarations of {}", package.name);
    }
    if !eligible.any(|usage| !usage.declaration.offline) {
        return None;
    }
    #[expect(
        clippy::pattern_type_mismatch,
        reason = "Sparse index URLs are borrowed from their package"
    )]
    match &package.source {
        Source::Sparse(url) => Some((package, url)),
        Source::OtherRegistry(source) => {
            eprintln!(
                "warning: skipping {} (registry {source} has no HTTP sparse index)",
                package.name
            );
            None
        }
        Source::Git(_) | Source::Path(_) => None,
    }
}
fn apply(manifest: &Manifest, edits: &[Edit<'_>]) -> Result<()> {
    let mut contents = manifest.contents.clone();
    let mut reverse_order: Vec<_> = edits.iter().collect();
    reverse_order.sort_unstable_by_key(|edit| core::cmp::Reverse(edit.declaration.span.start));
    for edit in reverse_order {
        let span = &edit.declaration.span;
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

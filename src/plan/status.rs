use super::check::MemberLocks;
use crate::{
    Failure, Result,
    lookup::{Observation, versions},
    manifest::{Declaration, Inventory, Manifest, Requirement, Section},
    output::{self, Output},
};
use alloc::collections::{BTreeMap, BTreeSet};
use error_stack::Report;
pub(super) fn inspect(
    inventory: &Inventory<'_>,
    manifest: &Manifest<'_>,
    declaration: &Declaration,
    snapshot: &Observation,
    locked: &MemberLocks,
    incompatible: bool,
    verbose: bool,
) -> Result<(Option<String>, Option<String>)> {
    #[expect(
        clippy::pattern_type_mismatch,
        reason = "Inspection borrows lookup results shared across manifests"
    )]
    let (status, replacement) = match snapshot {
        Observation::Registry(releases) => {
            let requirement = declaration.version.as_ref().ok_or_else(|| {
                Report::new(Failure("registry dependency has no version requirement"))
            })?;
            let latest = versions::newest(
                &requirement.parsed,
                releases,
                declaration.msrv.as_ref(),
                incompatible,
            );
            (
                verbose.then(|| {
                    let versions = locks(inventory, manifest, declaration, locked);
                    let available = latest.map_or_else(
                        || "no eligible stable release".to_owned(),
                        |release| format!("latest eligible {}", release.version),
                    );
                    format!("requires {}, {versions}, {available}", requirement.text)
                }),
                latest.and_then(|release| versions::upgrade(requirement, &release.version)),
            )
        }
        Observation::Git(current) => (
            verbose.then(|| {
                let source = declaration.package.source;
                let versions = locks(inventory, manifest, declaration, locked);
                format!("{source}, {versions}, Git reference {current}")
            }),
            None,
        ),
        Observation::Path(name, version) => {
            if name != &declaration.package.name {
                return Err(
                    Report::new(Failure("path dependency package name does not match")).attach(
                        format!("expected {}, found {name}", declaration.package.name),
                    ),
                );
            }
            if let Some(requirement) = declaration.version.as_ref()
                && !requirement.parsed.matches(version)
            {
                return Err(Report::new(Failure(
                    "local version does not satisfy dependency requirement",
                ))
                .attach(format!("requires {}, found {version}", requirement.text)));
            }
            (verbose.then(|| format!("local version {version}")), None)
        }
    };
    Ok((status, replacement))
}
fn locks(
    inventory: &Inventory<'_>,
    manifest: &Manifest<'_>,
    declaration: &Declaration,
    locked: &MemberLocks,
) -> String {
    let mut values = BTreeSet::new();
    let source = declaration.package.source;
    let shared = declaration.section == Section::Workspace;
    let workspace_owners = shared.then(|| {
        inventory
            .manifests
            .values()
            .filter(|owner| owner.inherited.contains_key(&declaration.key))
    });
    let direct_owner = (!shared).then_some(manifest);
    for owner in direct_owner
        .into_iter()
        .chain(workspace_owners.into_iter().flatten())
    {
        let Some(member) = owner.member else {
            continue;
        };
        for dependency in locked.get(&member.id).into_iter().flatten() {
            let locked_source = dependency.source_id();
            if dependency.name().as_str() != declaration.package.name
                || !(source == locked_source
                    || (source.is_crates_io() && locked_source.is_crates_io()))
                || declaration
                    .version
                    .as_ref()
                    .is_some_and(|req| !req.parsed.matches(dependency.version()))
            {
                continue;
            }
            let value = locked_source
                .precise_git_fragment()
                .map_or_else(|| dependency.version().to_string(), str::to_owned);
            values.insert(value);
        }
    }
    if values.is_empty() {
        "no matching lock entry".to_owned()
    } else {
        format!(
            "locked {}",
            values.into_iter().collect::<Vec<_>>().join(", ")
        )
    }
}
struct Usage<'manifest, 'workspace> {
    manifest: &'manifest Manifest<'workspace>,
    declaration: &'manifest Declaration,
    requirement: &'manifest Requirement,
}
pub(super) fn warn_on_mismatch<'manifest, 'workspace>(
    manifests: impl Iterator<Item = &'manifest Manifest<'workspace>>,
    output: &Output,
) where
    'workspace: 'manifest,
{
    let mut packages: BTreeMap<&str, Vec<Usage<'_, '_>>> = BTreeMap::new();
    for manifest in manifests {
        for declaration in &manifest.declarations {
            if let Some(requirement) = declaration.version.as_ref() {
                packages
                    .entry(declaration.package.name.as_str())
                    .or_default()
                    .push(Usage {
                        manifest,
                        declaration,
                        requirement,
                    });
            }
        }
    }
    for (name, usages) in packages {
        let Some((first, rest)) = usages.split_first() else {
            continue;
        };
        if !rest
            .iter()
            .any(|usage| usage.requirement.parsed != first.requirement.parsed)
        {
            continue;
        }
        let show_source = output.verbose()
            || rest
                .iter()
                .any(|usage| usage.declaration.package.source != first.declaration.package.source);
        output::warning(format_args!("inconsistent version requirements for {name}"));
        for usage in usages {
            let declaration = usage.declaration;
            let path = output.path(usage.manifest.path);
            let requirement = &usage.requirement.text;
            if show_source {
                eprintln!(
                    "  {path}  {declaration} = {requirement:?} ({})",
                    declaration.package.source
                );
            } else {
                eprintln!("  {path}  {declaration} = {requirement:?}");
            }
        }
    }
}

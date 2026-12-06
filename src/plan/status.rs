use crate::{
    Failure, Result,
    lookup::{self, Observation, sources::Source, versions},
    manifest::{Declaration, Manifest, Requirement, Section},
    output::{self, Output},
};
use alloc::collections::{BTreeMap, BTreeSet};
use error_stack::Report;
pub(super) fn inspect(
    manifest: &Manifest<'_>,
    declaration: &Declaration,
    manifests: &[Manifest<'_>],
    snapshot: &Observation,
    incompatible: bool,
) -> Result<(String, Option<String>)> {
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
            let locked = locks(manifest, declaration, manifests, false)?;
            let available = latest.map_or_else(
                || "no eligible stable release".to_owned(),
                |release| format!("latest eligible {}", release.version),
            );
            (
                format!("requires {}, {locked}, {available}", requirement.text),
                latest.and_then(|release| versions::upgrade(requirement, &release.version)),
            )
        }
        Observation::Git(heads) => {
            let Source::Git(ref_id) = &declaration.package.source else {
                return Err(Report::new(Failure("Git dependency has no source ID")));
            };
            let current = lookup::revision(ref_id, heads)?;
            let locked = locks(manifest, declaration, manifests, true)?;
            (format!("{ref_id}, {locked}, Git reference {current}"), None)
        }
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
            (format!("local version {version}"), None)
        }
    };
    Ok((status, replacement))
}
fn locks(
    manifest: &Manifest<'_>,
    declaration: &Declaration,
    manifests: &[Manifest<'_>],
    git: bool,
) -> Result<String> {
    let mut values = BTreeSet::new();
    for owner in owners(manifest, declaration, manifests) {
        let Some(member) = owner.member else {
            continue;
        };
        for dependency in &member.locked {
            let Some(source) = dependency.source.as_ref() else {
                continue;
            };
            if dependency.name.as_str() != declaration.package.name
                || !declaration.package.source.matches_lock(source)
            {
                continue;
            }
            let version = dependency.version.to_string();
            if let Some(requirement) = declaration.version.as_ref() {
                let parsed = version.parse().map_err(|error| {
                    Report::new(Failure("invalid locked version"))
                        .attach(format!("{version}: {error}"))
                })?;
                if !requirement.parsed.matches(&parsed) {
                    continue;
                }
            }
            if git {
                if let Some(commit) = source.precise() {
                    values.insert(commit.to_owned());
                }
            } else {
                values.insert(version);
            }
        }
    }
    if values.is_empty() {
        Ok("no matching lock entry".to_owned())
    } else {
        Ok(format!(
            "locked {}",
            values.into_iter().collect::<Vec<_>>().join(", ")
        ))
    }
}
fn owners<'plan, 'workspace>(
    manifest: &'plan Manifest<'workspace>,
    declaration: &'plan Declaration,
    manifests: &'plan [Manifest<'workspace>],
) -> impl Iterator<Item = &'plan Manifest<'workspace>> {
    manifests.iter().filter(move |owner| {
        if declaration.section == Section::Workspace {
            core::ptr::eq(owner.workspace, manifest.workspace)
                && owner.inherited.contains_key(&declaration.key)
        } else {
            core::ptr::eq(*owner, manifest)
        }
    })
}
struct Usage<'manifest, 'workspace> {
    manifest: &'manifest Manifest<'workspace>,
    declaration: &'manifest Declaration,
    requirement: &'manifest Requirement,
}
pub(super) fn warn_on_mismatch(manifests: &[Manifest<'_>], output: &Output) {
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
            let path = output.path(&usage.manifest.path);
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

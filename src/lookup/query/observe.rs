use super::{
    super::{
        Check, Observation,
        identity::PackageKey,
        versions::{self, Release},
    },
    Loaded, Package,
};
use crate::{Failure, Result, engine, output::Phase};
use alloc::sync::Arc;
use cargo::{
    sources::{
        IndexSummary,
        source::{QueryKind, Source},
    },
    workspace::Dependency,
};
use error_stack::{Report, ResultExt as _};
use futures::future::join_all;
use std::collections::HashMap;
pub(in crate::lookup) type Checked<'plan> = (&'plan Package, Check);
#[expect(
    clippy::future_not_send,
    reason = "Cargo sources run on the calling thread"
)]
pub(super) async fn group<'plan, 'context>(
    source: Result<Option<Loaded<'context>>>,
    group: Vec<&'plan Package>,
    known: Option<&HashMap<PackageKey<'plan>, Check>>,
    progress: Option<&Phase>,
) -> (Option<Box<dyn Source + 'context>>, Vec<Checked<'plan>>) {
    let (active, reusable) = match source {
        Ok(Some(loaded)) => loaded,
        unavailable => {
            let failure = unavailable.err().map(|error| {
                Arc::new(
                    Report::new(Failure("could not query dependency source"))
                        .attach(format!("{error:?}")),
                )
            });
            let checks: Vec<_> = group
                .into_iter()
                .map(|package| {
                    (
                        package,
                        failure
                            .as_ref()
                            .map_or(Ok(None), |error| Err(Arc::clone(error))),
                    )
                })
                .collect();
            if let Some(phase) = progress {
                phase.advance_by(checks.len());
            }
            return (None, checks);
        }
    };
    let reference = &*active;
    let checks = join_all(group.into_iter().map(|package| async move {
        let result =
            if let Some(observation) = known.and_then(|entries| entries.get(&package.key())) {
                observation.clone()
            } else {
                inspect(reference, package)
                    .await
                    .attach_with(|| reference.describe())
                    .map(Some)
                    .map_err(Arc::new)
            };
        if let Some(phase) = progress {
            phase.advance();
        }
        (package, result)
    }))
    .await;
    (reusable.then_some(active), checks)
}
#[expect(
    clippy::future_not_send,
    reason = "Cargo's source queries borrow a non-Sync source"
)]
async fn inspect(source: &dyn Source, package: &Package) -> Result<Observation> {
    let query = engine::result(
        Dependency::parse(package.name.as_str(), None, package.source),
        "invalid dependency query",
    )?;
    let kind = if package.source.is_path() {
        QueryKind::AlternativeNames
    } else {
        QueryKind::Exact
    };
    let entries = engine::result(
        source.query_vec(&query, kind).await,
        "could not query Cargo source",
    )?;
    if package.source.is_path() || package.source.is_git() {
        let resolved = entries
            .first()
            .ok_or_else(|| Report::new(Failure("dependency package is missing from its source")))?;
        let id = resolved.package_id();
        if package.source.is_path() {
            return Ok(Observation::Path(
                id.name().to_string(),
                id.version().clone(),
            ));
        }
        let revision = id
            .source_id()
            .precise_git_fragment()
            .ok_or_else(|| Report::new(Failure("Cargo did not resolve a Git revision")))?;
        return Ok(Observation::Git(revision.to_owned()));
    }
    let mut releases = Vec::new();
    for entry in entries {
        if let IndexSummary::Candidate(summary) = entry
            && summary.version().pre.is_empty()
        {
            releases.push(Release {
                version: summary.version().clone(),
                msrv: versions::rust_version(&summary),
            });
        }
    }
    releases.sort_unstable_by(|left, right| right.version.cmp_precedence(&left.version));
    Ok(Observation::Registry(releases.into()))
}

use super::{
    Observation, Package,
    versions::{self, Release},
};
use crate::{Failure, Result, engine, output::Phase};
use alloc::collections::{BTreeMap, BTreeSet};
use cargo::{
    GlobalContext,
    config::schema::SourceConfigDef,
    sources::{
        IndexSummary, SourceConfigMap,
        source::{QueryKind, Source},
    },
    util::cache_lock::CacheLockMode,
    workspace::{Dependency, SourceId},
};
use error_stack::{Report, ResultExt as _};
use futures::{executor::block_on, future::join_all};
pub(super) fn collect<'plan>(
    context: &GlobalContext,
    packages: impl Iterator<Item = &'plan Package>,
    progress: &Phase,
) -> Result<BTreeMap<&'plan Package, Result<Option<Observation>>>> {
    validate_replacements(context)?;
    let config = engine::result(
        SourceConfigMap::new(context),
        "could not load Cargo sources",
    )?;
    let cache = context.acquire_package_cache_lock(CacheLockMode::DownloadExclusive);
    let _guard = engine::result(cache, "could not lock Cargo's package cache")?;
    let mut groups = BTreeMap::<SourceId, Vec<&Package>>::new();
    for package in packages {
        groups.entry(package.source).or_default().push(package);
    }
    let checks = block_on(join_all(
        groups
            .into_iter()
            .map(|(id, group)| query_group(&config, id, group, progress)),
    ));
    Ok(checks.into_iter().flatten().collect())
}
fn validate_replacements(context: &GlobalContext) -> Result<()> {
    let configured: Option<BTreeMap<String, SourceConfigDef>> = engine::result(
        context.get(["source"]),
        "could not read Cargo source settings",
    )?;
    let Some(sources) = configured else {
        return Ok(());
    };
    let mut visited = BTreeSet::new();
    for start in sources.keys() {
        let mut chain = BTreeSet::new();
        let mut current = start.as_str();
        while !visited.contains(current) {
            let Some(next) = sources
                .get(current)
                .and_then(|source| source.replace_with.as_ref())
            else {
                break;
            };
            if !chain.insert(current) {
                return Err(
                    Report::new(Failure("cyclic Cargo source replacement")).attach(format!(
                        "source.{current}.replace-with in {}",
                        next.definition
                    )),
                );
            }
            current = &next.val;
        }
        visited.extend(chain);
    }
    Ok(())
}
#[expect(
    clippy::future_not_send,
    reason = "Cargo sources and their global context run on the calling thread"
)]
async fn query_group<'plan>(
    config: &SourceConfigMap<'_>,
    id: SourceId,
    group: Vec<&'plan Package>,
    progress: &Phase,
) -> Vec<(&'plan Package, Result<Option<Observation>>)> {
    let mut source = match engine::result(config.load(id), "could not load dependency source") {
        Ok(source) => source,
        Err(error) => {
            let cause = format!("{error:?}");
            return group
                .into_iter()
                .map(|package| {
                    let report = Report::new(Failure("could not query dependency source"))
                        .attach(cause.clone());
                    (package, progress.completed(Err(report)))
                })
                .collect();
        }
    };
    let effective = source.replaced_source_id();
    let remote = (effective.is_remote_registry() || effective.is_git())
        && effective.url().scheme() != "file";
    if remote && !config.gctx().network_allowed() {
        return group
            .into_iter()
            .map(|package| (package, progress.completed(Ok(None))))
            .collect();
    }
    source.set_quiet(true);
    source.invalidate_cache();
    let reference = &*source;
    join_all(group.into_iter().map(|package| async move {
        let result = inspect(reference, package)
            .await
            .attach_with(|| reference.describe());
        (package, progress.completed(result.map(Some)))
    }))
    .await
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
    Ok(Observation::Registry(releases))
}

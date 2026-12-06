use super::{
    Checks, Observation, Package, Sources,
    scope::Scopes,
    sparse::Sparse,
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
type Checked<'plan> = (&'plan Package, Result<Option<Observation>>);
type Loaded<'context> = (Box<dyn Source + 'context>, bool);
pub(super) fn collect<'plan, 'context>(
    context: &'context GlobalContext,
    packages: impl IntoIterator<Item = &'plan Package>,
    progress: &Phase,
    scopes: &mut Scopes<'context>,
) -> Result<(Checks<'plan>, Sources<'context>)> {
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
    let queried =
        block_on(join_all(groups.into_iter().map(|(id, group)| {
            query_group(load(&config, id, scopes), group, progress)
        })));
    let mut checks = BTreeMap::new();
    let mut sources = Vec::new();
    for (source, entries) in queried {
        checks.extend(entries);
        sources.extend(source);
    }
    Ok((Checks(checks), sources))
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
fn load<'context>(
    config: &SourceConfigMap<'context>,
    id: SourceId,
    scopes: &mut Scopes<'context>,
) -> Result<Option<Loaded<'context>>> {
    let mut source = engine::result(config.load(id), "could not load dependency source")?;
    let effective = source.replaced_source_id();
    let remote = (effective.is_remote_registry() || effective.is_git())
        && effective.url().scheme() != "file";
    if remote && !config.gctx().network_allowed() {
        return Ok(None);
    }
    source.set_quiet(true);
    source.invalidate_cache();
    if id.is_remote_registry()
        && effective.is_sparse()
        && let Some(queries) = scopes.queries(config.gctx())?
    {
        return Ok(Some((Box::new(Sparse::new(source, queries)), true)));
    }
    Ok(Some((source, false)))
}
#[expect(
    clippy::future_not_send,
    reason = "Cargo sources run on the calling thread"
)]
async fn query_group<'plan, 'context>(
    source: Result<Option<Loaded<'context>>>,
    group: Vec<&'plan Package>,
    progress: &Phase,
) -> (Option<Box<dyn Source + 'context>>, Vec<Checked<'plan>>) {
    let (active, reusable) = match source {
        Ok(Some(loaded)) => loaded,
        unavailable => {
            let cause = unavailable.err().map(|error| format!("{error:?}"));
            let checks = group
                .into_iter()
                .map(|package| {
                    let result = cause.as_ref().map_or(Ok(None), |message| {
                        Err(Report::new(Failure("could not query dependency source"))
                            .attach(message.clone()))
                    });
                    (package, progress.completed(result))
                })
                .collect();
            return (None, checks);
        }
    };
    let reference = &*active;
    let checks = join_all(group.into_iter().map(|package| async move {
        let result = inspect(reference, package)
            .await
            .attach_with(|| reference.describe());
        (package, progress.completed(result.map(Some)))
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
    Ok(Observation::Registry(releases))
}

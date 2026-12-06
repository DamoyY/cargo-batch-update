use super::{
    Batch, Package, Sources,
    identity::FullSource,
    registry::{Queries, Registry},
};
use crate::{Failure, Result, engine, output::Phase};
use alloc::{
    collections::{BTreeMap, BTreeSet},
    rc::Rc,
};
use cargo::{
    GlobalContext,
    config::schema::SourceConfigDef,
    sources::{SourceConfigMap, source::Source},
    util::cache_lock::CacheLockMode,
    workspace::{SourceId, SourceKind},
};
use error_stack::Report;
use futures::{executor::block_on, future::join_all};
use std::collections::HashMap;
mod observe;
use observe::Checked;
type Loaded<'context> = (Box<dyn Source + 'context>, bool);
pub(super) enum Pass<'batch, 'plan, 'context> {
    Warm(&'batch Rc<Queries>),
    Workspace {
        batch: Option<&'batch mut Batch<'plan, 'context>>,
        progress: &'batch Phase,
    },
}
pub(super) fn collect<'plan, 'context>(
    context: &'context GlobalContext,
    packages: impl IntoIterator<Item = &'plan Package>,
    pass: Pass<'_, 'plan, 'context>,
) -> Result<(Vec<Checked<'plan>>, Sources<'context>)> {
    validate_replacements(context)?;
    let config = engine::result(
        SourceConfigMap::new(context),
        "could not load Cargo sources",
    )?;
    let (queries, known, mut warmed, progress) = match pass {
        Pass::Warm(queries) => (Some(queries), None, Vec::new(), None),
        Pass::Workspace {
            batch: shared,
            progress,
        } => {
            if let Some(batch) = shared {
                let ready = batch.take_sources(context);
                (
                    Some(&batch.queries),
                    Some(&batch.observations),
                    ready,
                    Some(progress),
                )
            } else {
                (None, None, Vec::new(), Some(progress))
            }
        }
    };
    let mut groups = HashMap::<FullSource, Vec<&Package>>::new();
    for package in packages {
        groups
            .entry(FullSource(package.source))
            .or_default()
            .push(package);
    }
    let warmup = progress.is_none();
    let queries_needed = known.is_none_or(|observations| {
        groups
            .values()
            .flatten()
            .any(|package| !observations.contains_key(&package.key()))
    });
    let _guard = queries_needed
        .then(|| {
            engine::result(
                context.acquire_package_cache_lock(CacheLockMode::DownloadExclusive),
                "could not lock Cargo's package cache",
            )
        })
        .transpose()?;
    let queried = block_on(join_all(groups.into_iter().filter_map(|(id, group)| {
        let cached = warmed
            .iter()
            .position(|entry| entry.source_id().full_eq(id.0));
        let source = cached.map_or_else(
            || load(&config, id.0, queries, warmup),
            |index| Ok(Some((warmed.swap_remove(index), true))),
        );
        if warmup && matches!(source, Ok(None)) {
            return None;
        }
        Some(observe::group(source, group, known, progress))
    })));
    let mut checks = Vec::new();
    let mut sources = Vec::new();
    for (source, entries) in queried {
        checks.extend(entries);
        sources.extend(source);
    }
    Ok((checks, sources))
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
    queries: Option<&Rc<Queries>>,
    warmup: bool,
) -> Result<Option<Loaded<'context>>> {
    let mut source = engine::result(config.load(id), "could not load dependency source")?;
    let effective = source.replaced_source_id();
    let remote = (effective.is_remote_registry() || effective.is_git())
        && effective.url().scheme() != "file";
    if remote && !config.gctx().network_allowed() {
        return Ok(None);
    }
    let registry = id.is_remote_registry()
        && (effective.is_registry() || *effective.kind() == SourceKind::Directory);
    if warmup && !registry {
        return Ok(None);
    }
    source.set_quiet(true);
    source.invalidate_cache();
    if registry && let Some(cache) = queries {
        return Ok(Some((
            Box::new(Registry::new(source, Rc::clone(cache))),
            true,
        )));
    }
    Ok(Some((source, registry)))
}

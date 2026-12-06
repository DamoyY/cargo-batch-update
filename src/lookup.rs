use crate::{Failure, Result, manifest::Manifest, output::Phase, projects};
use alloc::collections::{BTreeMap, BTreeSet};
use core::fmt;
use error_stack::Report;
use rayon::prelude::{IntoParallelIterator as _, ParallelIterator as _};
use semver::Version;
use std::path::Path;
mod git;
mod registry;
pub(super) mod sources;
pub(super) mod versions;
pub(super) use git::revision;
use sources::{Index, Package, Source};
use versions::Release;
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Target<'plan> {
    Registry(&'plan Index, &'plan str),
    Git(&'plan reqwest::Url),
    Path(&'plan Path),
}
pub(super) enum Observation {
    Registry(Vec<Release>),
    Git(git::Heads),
    Path(String, Version),
}
pub(super) struct Results<'plan>(BTreeMap<Target<'plan>, Result<Observation>>);
impl<'plan> Results<'plan> {
    pub fn get(&self, package: &'plan Package, offline: bool) -> Option<&Result<Observation>> {
        let target = Target::new(package);
        if offline && target.remote() {
            None
        } else {
            self.0.get(&target)
        }
    }
    pub const fn len(&self) -> usize {
        self.0.len()
    }
    pub fn failures(&self) -> impl Iterator<Item = (impl fmt::Display, &Report<Failure>)> {
        self.0.iter().filter_map(|(&target, result)| {
            let error = result.as_ref().err()?;
            Some((target, error))
        })
    }
}
impl<'plan> Target<'plan> {
    fn new(package: &'plan Package) -> Self {
        #[expect(
            clippy::pattern_type_mismatch,
            reason = "Each lookup key borrows the dependency source"
        )]
        match &package.source {
            Source::Registry { index, id: _ } => Self::Registry(index, &package.name),
            Source::Git(id) => Self::Git(id.url()),
            Source::Path(path) => Self::Path(path),
        }
    }
    fn remote(self) -> bool {
        match self {
            Self::Registry(index, _) => index.remote(),
            Self::Git(url) => url.scheme() != "file",
            Self::Path(_) => false,
        }
    }
}
impl fmt::Display for Target<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Registry(index, name) => write!(f, "{name} ({index})"),
            Self::Git(url) => write!(f, "Git {url}"),
            Self::Path(path) => path.display().fmt(f),
        }
    }
}
pub(super) fn fetch<'plan>(manifests: &'plan [Manifest<'_>]) -> Results<'plan> {
    let mut targets = BTreeSet::new();
    for manifest in manifests {
        for declaration in &manifest.declarations {
            let target = Target::new(&declaration.package);
            if !manifest.offline() || !target.remote() {
                targets.insert(target);
            }
        }
    }
    let progress = Phase::start("Resolve", targets.len(), "lookup");
    let mut groups = BTreeMap::<&Index, Vec<&str>>::new();
    let mut repositories = Vec::new();
    let mut paths = Vec::new();
    for target in targets {
        match target {
            Target::Registry(index, name) => {
                groups.entry(index).or_default().push(name);
            }
            Target::Git(url) => repositories.push(url),
            Target::Path(path) => paths.push(path),
        }
    }
    let registries = groups.into_par_iter().flat_map_iter(|(index, names)| {
        registry::lookup_group(index, names, &progress)
            .into_iter()
            .map(move |(name, releases)| {
                (
                    Target::Registry(index, name),
                    releases.map(Observation::Registry),
                )
            })
    });
    let git = repositories.into_par_iter().map(|url| {
        let heads = git::heads(url).map(Observation::Git);
        (Target::Git(url), progress.completed(heads))
    });
    let local = paths.into_par_iter().map(|path| {
        (
            Target::Path(path),
            progress.completed(
                projects::local_version(path)
                    .map(|(name, version)| Observation::Path(name, version)),
            ),
        )
    });
    Results(registries.chain(git).chain(local).collect())
}

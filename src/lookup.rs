use crate::{
    Result,
    manifest::Manifest,
    projects,
    sources::{Index, Package, Source},
    versions::Release,
};
use alloc::collections::{BTreeMap, BTreeSet};
use rayon::prelude::{IntoParallelIterator as _, ParallelIterator as _};
use semver::Version;
use std::path::Path;
mod git;
mod registry;
pub(super) use git::revision;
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
    pub fn counts(&self) -> (usize, usize, usize) {
        let mut registries = 0_usize;
        let mut repositories = 0_usize;
        let mut paths = 0_usize;
        for &target in self.0.keys() {
            match target {
                Target::Registry(..) => registries += 1,
                Target::Git(_) => repositories += 1,
                Target::Path(_) => paths += 1,
            }
        }
        (registries, repositories, paths)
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
pub(super) fn fetch<'plan>(manifests: &'plan [Manifest<'_>]) -> Result<Results<'plan>> {
    let mut targets = BTreeSet::new();
    for manifest in manifests {
        for declaration in &manifest.declarations {
            let target = Target::new(&declaration.package);
            if !manifest.offline() || !target.remote() {
                targets.insert(target);
            }
        }
    }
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
    if !repositories.is_empty() || groups.keys().any(|index| matches!(index, Index::Git(_))) {
        git::set_timeouts()?;
    }
    let registries = groups.into_par_iter().flat_map_iter(|(index, names)| {
        registry::lookup_group(index, names)
            .into_iter()
            .map(move |(name, releases)| {
                (
                    Target::Registry(index, name),
                    releases.map(Observation::Registry),
                )
            })
    });
    let git = repositories
        .into_par_iter()
        .map(|url| (Target::Git(url), git::heads(url).map(Observation::Git)));
    let local = paths.into_par_iter().map(|path| {
        (
            Target::Path(path),
            projects::local_version(path).map(|(name, version)| Observation::Path(name, version)),
        )
    });
    Ok(Results(registries.chain(git).chain(local).collect()))
}

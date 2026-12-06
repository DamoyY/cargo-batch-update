use super::{
    git,
    sources::Index,
    versions::{self, Release},
};
use crate::{Failure, Result, output::Phase};
use alloc::collections::BTreeMap;
use error_stack::{Report, ResultExt as _};
use rayon::prelude::{IntoParallelIterator as _, ParallelIterator as _};
use reqwest::{Url, blocking::Client};
use semver::Version;
use std::{fs, path::Path};
use tame_index::{IndexKrate, KrateName};
use toml_edit::Document;
impl Index {
    pub(crate) fn remote(&self) -> bool {
        #[expect(
            clippy::pattern_type_mismatch,
            reason = "The Git index URL is borrowed"
        )]
        match self {
            Self::Sparse(_) => true,
            Self::Git(url) => url.scheme() != "file",
            Self::Directory(_) | Self::Local(_) => false,
        }
    }
}
type Checked<'names> = Vec<(&'names str, Result<Vec<Release>>)>;
pub(super) fn lookup_group<'names>(
    index: &Index,
    names: Vec<&'names str>,
    progress: &Phase,
) -> Checked<'names> {
    #[expect(
        clippy::pattern_type_mismatch,
        reason = "Lookups borrow the configured index location"
    )]
    let checks = match index {
        Index::Sparse(url) => sparse_entries(url, &names, progress),
        Index::Git(url) => git_entries(url, &names, progress),
        Index::Local(path) => Ok(names
            .iter()
            .map(|&name| (name, progress.completed(local_entry(path, name))))
            .collect()),
        Index::Directory(path) => directory_entries(path, &names, progress),
    };
    checks.unwrap_or_else(|error| {
        let cause = format!("{error:?}");
        names
            .into_iter()
            .map(|name| {
                let report =
                    Report::new(Failure("could not load registry index")).attach(cause.clone());
                (name, progress.completed(Err(report)))
            })
            .collect()
    })
}
fn sparse_entries<'names>(
    url: &Url,
    names: &[&'names str],
    progress: &Phase,
) -> Result<Checked<'names>> {
    let client = Client::builder()
        .user_agent(concat!(
            env!("CARGO_PKG_NAME"),
            "/",
            env!("CARGO_PKG_VERSION")
        ))
        .build()
        .change_context(Failure("could not start sparse index HTTP client"))?;
    Ok(names
        .into_par_iter()
        .map(|&name| (name, progress.completed(sparse_entry(&client, url, name))))
        .collect())
}
fn sparse_entry(client: &Client, base: &Url, name: &str) -> Result<Vec<Release>> {
    let url = base
        .join(&entry_path(name)?)
        .change_context(Failure("could not build crate index URL"))?;
    let response = client
        .get(url)
        .send()
        .change_context(Failure("could not fetch sparse index entry"))?;
    let data = response
        .error_for_status()
        .change_context(Failure("sparse index returned an HTTP error"))?
        .bytes()
        .change_context(Failure("could not read sparse index response"))?;
    releases(&data)
}
fn git_entries<'names>(
    url: &Url,
    names: &[&'names str],
    progress: &Phase,
) -> Result<Checked<'names>> {
    let checkout = git::open_index(url)?;
    let repo = checkout.repository();
    let failure = || Failure("could not read Git registry index");
    let head = repo.head_tree().change_context_lazy(failure)?;
    Ok(names
        .iter()
        .map(|&name| {
            let lookup = || {
                let relative = entry_path(name)?;
                let entry = head
                    .lookup_entry_by_path(&relative)
                    .change_context_lazy(failure)?
                    .ok_or_else(|| Report::new(failure()).attach(relative))?;
                let blob = repo.find_blob(entry.id()).change_context_lazy(failure)?;
                releases(&blob.data)
            };
            (name, progress.completed(lookup()))
        })
        .collect())
}
fn local_entry(index: &Path, name: &str) -> Result<Vec<Release>> {
    let path = index.join("index").join(entry_path(name)?);
    let data = fs::read(&path)
        .change_context(Failure("could not read local registry entry"))
        .attach_with(|| path.display().to_string())?;
    releases(&data)
}
fn directory_entries<'names>(
    path: &Path,
    names: &[&'names str],
    progress: &Phase,
) -> Result<Checked<'names>> {
    let mut crates = BTreeMap::<String, Vec<Release>>::new();
    let failure = || Failure("could not read vendored packages");
    for child in fs::read_dir(path).change_context_lazy(failure)? {
        let entry = child.change_context_lazy(failure)?;
        if entry.file_type().change_context_lazy(failure)?.is_dir() {
            let manifest = entry.path().join("Cargo.toml");
            let (name, release) =
                vendored_release(&manifest).attach_with(|| manifest.display().to_string())?;
            if release.version.pre.is_empty() {
                crates.entry(name).or_default().push(release);
            }
        }
    }
    Ok(names
        .iter()
        .map(|&name| {
            let mut entries = crates.remove(name).unwrap_or_default();
            sort_releases(&mut entries);
            (name, progress.completed(Ok(entries)))
        })
        .collect())
}
fn vendored_release(path: &Path) -> Result<(String, Release)> {
    let failure = || Failure("invalid vendored package manifest");
    let contents = fs::read_to_string(path).change_context_lazy(failure)?;
    let document = Document::parse(contents.as_str()).change_context_lazy(failure)?;
    let package = document
        .get("package")
        .ok_or_else(|| Report::new(failure()))?;
    let field = |key| package.get(key).and_then(toml_edit::Item::as_str);
    let name =
        field("name").ok_or_else(|| Report::new(failure()).attach("missing package.name"))?;
    let raw =
        field("version").ok_or_else(|| Report::new(failure()).attach("missing package.version"))?;
    let version = Version::parse(raw)
        .change_context_lazy(failure)
        .attach_with(|| raw.to_owned())?;
    let msrv = field("rust-version")
        .map(versions::rust_version)
        .transpose()?;
    Ok((name.to_owned(), Release { version, msrv }))
}
fn entry_path(name: &str) -> Result<String> {
    let krate = KrateName::try_from(name).change_context(Failure("invalid crate name"))?;
    Ok(krate.relative_path(Some('/')))
}
fn releases(data: &[u8]) -> Result<Vec<Release>> {
    let entry = IndexKrate::from_slice(data)
        .change_context(Failure("could not parse registry index entry"))?;
    let mut releases = Vec::new();
    for published in entry.versions.iter().filter(|version| !version.is_yanked()) {
        let version = Version::parse(&published.version)
            .change_context(Failure("invalid published version in index"))
            .attach_with(|| published.version.to_string())?;
        if version.pre.is_empty() {
            let msrv = published
                .rust_version
                .as_deref()
                .map(versions::rust_version)
                .transpose()?;
            releases.push(Release { version, msrv });
        }
    }
    sort_releases(&mut releases);
    Ok(releases)
}
fn sort_releases(releases: &mut [Release]) {
    releases.sort_unstable_by(|left, right| right.version.cmp_precedence(&left.version));
}

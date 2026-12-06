use crate::{Failure, Result};
use alloc::collections::BTreeMap;
use cargo_lock::{SourceId, package::GitReference};
use core::num::NonZeroU32;
use error_stack::{Report, ResultExt as _};
use gix::{
    ObjectId, Repository,
    bstr::{BStr, BString, ByteSlice as _},
    error::ResultExt as _,
    progress::Discard,
    protocol::transport::client::blocking_io::{Transport, http::Options as HttpOptions},
    remote::{
        ConfiguredName, Connection, Direction,
        fetch::{Shallow, Tags},
        ref_map,
    },
};
use hyper_util::client::proxy::matcher::Matcher;
use reqwest::Url;
use std::path::PathBuf;
use tempfile::TempDir;
pub(super) type Heads = BTreeMap<BString, ObjectId>;
const NETWORK_CONFIG: [&str; 4] = [
    "gitoxide.http.connectTimeout=10000",
    "http.lowSpeedTime=15",
    "http.lowSpeedLimit=1",
    "gitoxide.credentials.terminalPrompt=false",
];
fn file_path(url: &Url) -> Result<PathBuf> {
    url.to_file_path().map_err(|()| {
        Report::new(Failure("invalid file URL for Git repository")).attach(url.to_string())
    })
}
pub(super) fn heads(url: &Url) -> Result<Heads> {
    if url.scheme() == "file" {
        return local_heads(url);
    }
    let failure = || Failure("could not query Git references");
    let temp = tempfile::tempdir().change_context_lazy(failure)?;
    let mut repo = gix::init_bare(temp.path()).change_context_lazy(failure)?;
    let mut config = repo.config_snapshot_mut();
    config
        .append_config(NETWORK_CONFIG, gix::config::Source::Api)
        .change_context_lazy(failure)?;
    config.commit().change_context_lazy(failure)?;
    let remote = repo
        .remote_at(url.as_str())
        .change_context_lazy(failure)?
        .with_fetch_tags(Tags::None);
    let mut connection = remote
        .connect(Direction::Fetch)
        .change_context_lazy(failure)?;
    configure_proxy(&mut connection).change_context_lazy(failure)?;
    let (refs, _) = connection
        .ref_map(
            Discard,
            ref_map::Options {
                prefix_from_spec_as_filter_on_remote: false,
                ..ref_map::Options::default()
            },
        )
        .change_context_lazy(failure)?;
    let mut heads = Heads::new();
    for reference in refs.remote_refs {
        let (name, target, peeled) = reference.unpack();
        if let Some(id) = target {
            insert_head(
                &mut heads,
                name,
                id.to_owned(),
                peeled.map(ToOwned::to_owned),
            );
        }
    }
    Ok(heads)
}
fn configure_proxy(connection: &mut Connection<'_, '_, '_, impl Transport>) -> gix::Result<()> {
    let url = connection.transport_mut().to_url().into_owned();
    let remote = connection.remote();
    let Some(options) = remote.repo().transport_options(
        url.as_bstr(),
        remote.configured_name().map(ConfiguredName::as_config_key),
    )?
    else {
        return Ok(());
    };
    let mut http = options.downcast::<HttpOptions>().map_err(|_options| {
        gix::error::message("invalid Git HTTP transport options").validation_error()
    })?;
    if http.proxy.is_none() {
        let endpoint = url
            .to_str()
            .or_error()?
            .parse()
            .map_err(gix::Error::from_error)?;
        http.proxy = Matcher::from_system()
            .intercept(&endpoint)
            .map(|proxy| proxy.uri().to_string());
    }
    connection.set_transport_options(http);
    Ok(())
}
fn local_heads(url: &Url) -> Result<Heads> {
    let failure = || Failure("could not read local Git references");
    let repo = gix::open(file_path(url)?).change_context_lazy(failure)?;
    let mut heads = Heads::new();
    if let Some(id) = repo.head().change_context_lazy(failure)?.id() {
        heads.insert(BString::from("HEAD"), id.detach());
    }
    let references = repo.references().change_context_lazy(failure)?;
    for item in references.all().change_context_lazy(failure)? {
        let mut reference = item.change_context_lazy(failure)?;
        let name = reference.name().as_bstr().to_owned();
        let target = reference
            .follow_to_object()
            .change_context_lazy(failure)?
            .detach();
        let peeled = reference
            .peel_to_id()
            .change_context_lazy(failure)?
            .detach();
        insert_head(
            &mut heads,
            name.as_ref(),
            target,
            (target != peeled).then_some(peeled),
        );
    }
    Ok(heads)
}
fn insert_head(heads: &mut Heads, name: &BStr, target: ObjectId, peeled: Option<ObjectId>) {
    heads.insert(name.to_owned(), target);
    if let Some(id) = peeled {
        let mut peeled_name = name.to_owned();
        peeled_name.extend_from_slice(b"^{}");
        heads.insert(peeled_name, id);
    }
}
pub(in crate::lookup) fn open_index(url: &Url) -> Result<Checkout> {
    let failure = || Failure("could not open Git registry index");
    if url.scheme() == "file" {
        let repo = gix::open(file_path(url)?).change_context_lazy(failure)?;
        return Ok(Checkout { repo, _temp: None });
    }
    let temp = tempfile::tempdir().change_context_lazy(failure)?;
    let mut clone = gix::prepare_clone_bare(url.as_str(), temp.path())
        .change_context_lazy(failure)?
        .with_in_memory_config_overrides(NETWORK_CONFIG)
        .with_shallow(Shallow::DepthAtRemote(NonZeroU32::MIN))
        .with_revision(Some("HEAD"))
        .change_context_lazy(failure)?
        .configure_connection(configure_proxy);
    let (repo, _) = clone
        .fetch_only(Discard, &|| false)
        .change_context_lazy(failure)?;
    Ok(Checkout {
        repo,
        _temp: Some(temp),
    })
}
pub(super) struct Checkout {
    repo: Repository,
    _temp: Option<TempDir>,
}
impl Checkout {
    pub const fn repository(&self) -> &Repository {
        &self.repo
    }
}
pub(crate) fn revision(id: &SourceId, heads: &Heads) -> Result<String> {
    let reference = id
        .git_reference()
        .ok_or_else(|| Report::new(Failure("dependency has no Git reference")))?;
    #[expect(
        clippy::pattern_type_mismatch,
        reason = "The configured reference is borrowed from Cargo's source ID"
    )]
    let name = match reference {
        GitReference::DefaultBranch => "HEAD".to_owned(),
        GitReference::Branch(branch) => format!("refs/heads/{branch}"),
        GitReference::Tag(tag) => format!("refs/tags/{tag}"),
        GitReference::Rev(rev) => {
            if (4..=40).contains(&rev.len()) && rev.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Ok(rev.to_ascii_lowercase());
            }
            rev.to_owned()
        }
    };
    let oid = heads
        .get(format!("{name}^{{}}").as_bytes().as_bstr())
        .or_else(|| heads.get(name.as_bytes().as_bstr()))
        .ok_or_else(|| Report::new(Failure("Git reference was not advertised")).attach(name))?;
    Ok(oid.to_string())
}

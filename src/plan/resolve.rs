use super::{Edit, ManifestEdits, WorkspaceEdits, locked::LockEdit, patches};
use crate::{
    Failure, Result,
    engine::{self, Engine},
    lookup::Sources,
    manifest::{Manifest, Section},
    projects,
};
use cargo::{
    GlobalContext, ops,
    resolver::{CliFeatures, HasDevUnits, ResolveVersion},
    workspace::{Dependency, Workspace as CargoWorkspace},
};
use error_stack::Report;
use semver::VersionReq;
pub(super) fn plan<'workspace>(
    edits: &WorkspaceEdits<'_, 'workspace>,
    sources: Sources<'workspace>,
) -> Result<Option<LockEdit>> {
    let workspace = edits.inventory.workspace;
    let engine = &workspace.engine;
    edits.inventory.verify()?;
    let root_edits = edits.manifests.get(workspace.root_manifest.as_path());
    if let Some(changes) = root_edits
        && changes
            .edits
            .iter()
            .any(|edit| edit.declaration.section.patch_name().is_some())
    {
        let mut patched = Engine::new(engine.context().cwd())?.with_proxy()?;
        patched.update(|context| patches::project(context, changes))?;
        return patched.diagnose(resolve_workspace(
            edits,
            root_edits,
            patched.context(),
            Vec::new(),
        ));
    }
    engine.diagnose(resolve_workspace(
        edits,
        root_edits,
        engine.context(),
        sources,
    ))
}
fn resolve_workspace<'context>(
    edits: &WorkspaceEdits<'_, '_>,
    root_edits: Option<&ManifestEdits<'_, '_>>,
    context: &'context GlobalContext,
    sources: Sources<'context>,
) -> Result<Option<LockEdit>> {
    let workspace = edits.inventory.workspace;
    let mut native = engine::workspace(&workspace.root_manifest, context)?;
    project_requirements(&mut native, edits, root_edits)?;
    let path = native.lock_root().as_path_unlocked().join("Cargo.lock");
    if path != workspace.lockfile.path {
        return Err(Report::new(Failure(
            "Cargo lockfile path changed while planning the upgrade",
        ))
        .attach(format!(
            "{} → {}",
            workspace.lockfile.path.display(),
            path.display()
        )));
    }
    let previous = &workspace.lockfile.contents;
    let resolved = workspace.resolved.as_ref();
    let mut registry = engine::result(native.package_registry(), "could not load Cargo sources")?;
    if context
        .get_env_os("__CARGO_TEST_DEPENDENCY_CONFUSION_VULNERABILITY_DO_NOT_USE_THIS")
        .is_none()
    {
        for source in sources {
            registry.add_preloaded(source);
        }
    }
    let mut next = engine::result(
        ops::resolve_with_previous(
            &mut registry,
            &native,
            &CliFeatures::new_all(true),
            HasDevUnits::Yes,
            resolved,
            Some(&|_| false),
            &[],
            true,
        ),
        "could not resolve upgraded dependencies",
    )?;
    let contents = engine::result(
        ops::resolve_to_string(&native, &next),
        "could not encode Cargo.lock",
    )?;
    if previous
        .as_deref()
        .is_some_and(|snapshot| snapshot.lines().eq(contents.lines()))
    {
        workspace.lockfile.verify()?;
        return Ok(None);
    }
    let version = ResolveVersion::with_rust_version(native.lowest_rust_version());
    let updated = if next.version() < version {
        next.set_version(version);
        engine::result(
            ops::resolve_to_string(&native, &next),
            "could not encode Cargo.lock",
        )?
    } else {
        contents
    };
    workspace.lockfile.verify()?;
    Ok(Some(LockEdit::new(
        path,
        previous.clone(),
        updated,
        resolved,
        &next,
    )))
}
fn project_requirements(
    workspace: &mut CargoWorkspace<'_>,
    edits: &WorkspaceEdits<'_, '_>,
    root_edits: Option<&ManifestEdits<'_, '_>>,
) -> Result<()> {
    for package in workspace.members_mut() {
        let path = projects::canonical(package.manifest_path())?;
        let manifest = edits
            .inventory
            .manifests
            .get(path.as_path())
            .ok_or_else(|| {
                Report::new(Failure(
                    "Cargo workspace members changed while planning the upgrade",
                ))
                .attach(path.display().to_string())
            })?;
        let changes = edits.manifests.get(path.as_path());
        if changes.is_none() && (root_edits.is_none() || manifest.inherited.is_empty()) {
            continue;
        }
        let summary = package
            .summary()
            .clone()
            .try_map_dependencies(|mut dependency| {
                if let Some(edit) = requirement(manifest, &dependency, changes, root_edits) {
                    dependency.set_version_req(VersionReq::parse(&edit.replacement)?.into());
                }
                Ok(dependency)
            });
        *package.manifest_mut().summary_mut() =
            engine::result(summary, "invalid planned dependency requirement")?;
    }
    Ok(())
}
fn requirement<'edits>(
    manifest: &Manifest<'_>,
    dependency: &Dependency,
    changes: Option<&'edits ManifestEdits<'_, '_>>,
    root_edits: Option<&'edits ManifestEdits<'_, '_>>,
) -> Option<&'edits Edit<'edits>> {
    let name = dependency.name_in_toml();
    if manifest.inherits(name.as_str(), dependency) {
        root_edits?.edits.iter().find(|edit| {
            edit.declaration.section == Section::Workspace && edit.declaration.key == name.as_str()
        })
    } else {
        changes?.edits.iter().find(|edit| {
            edit.declaration.key == name.as_str() && edit.declaration.section.matches(dependency)
        })
    }
}

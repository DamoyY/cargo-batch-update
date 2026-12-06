use super::{
    Edit, ManifestEdits, WorkspaceEdits,
    locked::{LockEdit, Previous},
    patches,
};
use crate::{
    Failure, Result,
    engine::{self, Engine},
    lookup::Sources,
    manifest::{Manifest, Section},
    projects,
};
use cargo::{
    ops,
    resolver::{CliFeatures, HasDevUnits, ResolveVersion},
    workspace::{Dependency, Workspace as CargoWorkspace},
};
use error_stack::Report;
use semver::VersionReq;
pub(super) fn plan<'workspace>(
    edits: &WorkspaceEdits<'_, 'workspace>,
    previous: &Previous,
    sources: Sources<'workspace>,
    native: CargoWorkspace<'workspace>,
) -> Result<Option<LockEdit>> {
    let workspace = edits.inventory.workspace;
    let engine = &workspace.engine;
    edits.inventory.verify(|_| true)?;
    let root_edits = edits.manifests.get(workspace.root_manifest.as_path());
    if let Some(changes) = root_edits
        && changes
            .edits
            .iter()
            .any(|edit| edit.declaration.section.patch_name().is_some())
    {
        let mut patched = Engine::new(engine.context().cwd())?.with_proxy()?;
        patched.update(|context| patches::project(context, changes, &native))?;
        let patched_native = engine::workspace(&workspace.root_manifest, patched.context())?;
        return patched.diagnose(resolve_workspace(
            edits,
            root_edits,
            previous,
            patched_native,
            Vec::new(),
        ));
    }
    engine.diagnose(resolve_workspace(
        edits, root_edits, previous, native, sources,
    ))
}
fn resolve_workspace<'context>(
    edits: &WorkspaceEdits<'_, '_>,
    root_edits: Option<&ManifestEdits<'_, '_>>,
    previous: &Previous,
    mut native: CargoWorkspace<'context>,
    sources: Sources<'context>,
) -> Result<Option<LockEdit>> {
    project_requirements(&mut native, edits, root_edits)?;
    let path = native.lock_root().as_path_unlocked().join("Cargo.lock");
    if path != previous.snapshot.path {
        return Err(Report::new(Failure(
            "Cargo lockfile path changed while planning the upgrade",
        ))
        .attach(format!(
            "{} → {}",
            previous.snapshot.path.display(),
            path.display()
        )));
    }
    let snapshot = &previous.snapshot;
    let resolved = previous.resolved.as_ref();
    let mut registry = engine::result(native.package_registry(), "could not load Cargo sources")?;
    if native
        .gctx()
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
    if snapshot
        .contents
        .as_deref()
        .is_some_and(|original| original.lines().eq(contents.lines()))
    {
        snapshot.verify()?;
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
    snapshot.verify()?;
    Ok(Some(LockEdit::new(updated, resolved, &next)))
}
fn project_requirements(
    workspace: &mut CargoWorkspace<'_>,
    edits: &WorkspaceEdits<'_, '_>,
    root_edits: Option<&ManifestEdits<'_, '_>>,
) -> Result<()> {
    let root = &edits.inventory.workspace.root_manifest;
    let expected_root = edits
        .inventory
        .manifests
        .get(root.as_path())
        .ok_or_else(|| {
            Report::new(Failure("missing workspace root manifest"))
                .attach(root.display().to_string())
        })?;
    unchanged(expected_root, workspace.root_maybe().contents())?;
    for package in workspace.members_mut() {
        let package_path = package.manifest_path();
        let manifests = &edits.inventory.manifests;
        let manifest = if let Some(entry) = manifests.get(package_path) {
            entry
        } else {
            let path = projects::canonical(package_path)?;
            manifests.get(path.as_path()).ok_or_else(|| {
                Report::new(Failure(
                    "Cargo workspace members changed while planning the upgrade",
                ))
                .attach(path.display().to_string())
            })?
        };
        unchanged(manifest, package.manifest().contents())?;
        let changes = edits.manifests.get(manifest.path);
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
fn unchanged(manifest: &Manifest<'_>, contents: Option<&str>) -> Result<()> {
    if contents != Some(manifest.contents) {
        return Err(
            Report::new(Failure("project file changed while planning the upgrade"))
                .attach(manifest.path.display().to_string()),
        );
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

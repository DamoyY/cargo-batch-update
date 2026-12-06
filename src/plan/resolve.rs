use super::{Edit, ManifestEdits, locked::LockEdit, patches, write};
use crate::{
    Failure, Result, engine,
    manifest::{Manifest, Section},
    projects::{self, Workspace},
};
use cargo::{
    GlobalContext, ops,
    resolver::{CliFeatures, HasDevUnits, ResolveVersion},
    workspace::{Dependency, Workspace as CargoWorkspace},
};
use error_stack::Report;
use semver::VersionReq;
pub(super) fn plan(
    workspace: &Workspace,
    manifests: &[&Manifest<'_>],
    edits: &[&ManifestEdits<'_, '_>],
) -> Result<Option<LockEdit>> {
    let root = projects::parent(&workspace.root_manifest)?;
    engine::run(root, |context| {
        resolve_workspace(workspace, manifests, edits, context)
    })
}
fn resolve_workspace(
    workspace: &Workspace,
    manifests: &[&Manifest<'_>],
    edits: &[&ManifestEdits<'_, '_>],
    context: &mut GlobalContext,
) -> Result<Option<LockEdit>> {
    engine::configure_proxy(context)?;
    for manifest in manifests {
        write::verify(&manifest.path, Some(&manifest.contents))?;
    }
    let root_edits = edits
        .iter()
        .copied()
        .find(|edit| edit.manifest.path == workspace.root_manifest);
    if let Some(changes) = root_edits {
        patches::project(context, changes)?;
    }
    let mut native = engine::workspace(&workspace.root_manifest, context)?;
    project_requirements(&mut native, manifests, edits, root_edits)?;
    let path = native.lock_root().as_path_unlocked().join("Cargo.lock");
    let previous = write::read(&path)?;
    let resolved = engine::result(
        ops::load_pkg_lockfile(&native),
        "could not load Cargo resolution",
    )?;
    let mut registry = engine::result(native.package_registry(), "could not load Cargo sources")?;
    let mut next = engine::result(
        ops::resolve_with_previous(
            &mut registry,
            &native,
            &CliFeatures::new_all(true),
            HasDevUnits::Yes,
            resolved.as_ref(),
            Some(&|_| false),
            &[],
            true,
        ),
        "could not resolve upgraded dependencies",
    )?;
    write::verify(&path, previous.as_deref())?;
    let contents = engine::result(
        ops::resolve_to_string(&native, &next),
        "could not encode Cargo.lock",
    )?;
    if previous
        .as_deref()
        .is_some_and(|snapshot| snapshot.lines().eq(contents.lines()))
    {
        return Ok(None);
    }
    let version = ResolveVersion::with_rust_version(native.lowest_rust_version());
    if next.version() < version {
        next.set_version(version);
    }
    let updated = engine::result(
        ops::resolve_to_string(&native, &next),
        "could not encode Cargo.lock",
    )?;
    Ok(Some(LockEdit::new(
        path,
        previous,
        updated,
        resolved.as_ref(),
        &next,
    )))
}
fn project_requirements(
    workspace: &mut CargoWorkspace<'_>,
    manifests: &[&Manifest<'_>],
    edits: &[&ManifestEdits<'_, '_>],
    root_edits: Option<&ManifestEdits<'_, '_>>,
) -> Result<()> {
    for package in workspace.members_mut() {
        let path = projects::canonical(package.manifest_path())?;
        let manifest = manifests
            .iter()
            .copied()
            .find(|entry| entry.path == path)
            .ok_or_else(|| {
                Report::new(Failure(
                    "Cargo workspace members changed while planning the upgrade",
                ))
                .attach(path.display().to_string())
            })?;
        let changes = edits
            .iter()
            .copied()
            .find(|entry| entry.manifest.path == path);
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

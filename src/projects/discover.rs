use super::{Workspace, inspect, parent};
use crate::{
    Failure, Result,
    engine::Engine,
    output::{Output, Phase, Summary},
};
use alloc::collections::{BTreeMap, BTreeSet};
use error_stack::{Report, ResultExt as _};
use rayon::prelude::*;
use std::{
    fs,
    path::{Path, PathBuf},
};
struct Inputs {
    index: usize,
    manifests: Vec<PathBuf>,
    probe: Option<Engine>,
}
pub(crate) fn discover(
    mut dirs: Vec<PathBuf>,
    list: Option<&Path>,
    output: &Output,
    summary: &mut Summary,
) -> Vec<Workspace> {
    if let Some(path) = list {
        match read_list(path) {
            Ok(entries) if dirs.is_empty() && entries.is_empty() => {
                let error = Report::new(Failure("project list contains no directories"));
                summary.input_failed(output, path, &error);
            }
            Ok(entries) => dirs.extend(entries),
            Err(error) => summary.input_failed(output, path, &error),
        }
    } else if dirs.is_empty() {
        dirs.push(PathBuf::from("."));
    }
    let progress = Phase::start("Discover", dirs.len(), "input");
    let roots: Vec<_> = dirs
        .par_iter()
        .map(|dir| progress.completed(inspect::root(dir)))
        .collect();
    drop(progress);
    let mut inputs_by_root = BTreeMap::<PathBuf, Inputs>::new();
    for (index, (dir, result)) in dirs.iter().zip(roots).enumerate() {
        match result {
            Ok((manifest, root, probe)) => {
                let grouped = inputs_by_root.entry(root).or_insert_with(|| Inputs {
                    index,
                    manifests: Vec::new(),
                    probe: None,
                });
                grouped.manifests.push(manifest);
                if grouped.probe.is_none() {
                    grouped.probe = probe;
                }
            }
            Err(error) => summary.input_failed(output, dir, &error),
        }
    }
    let mut groups: Vec<_> = inputs_by_root.into_iter().collect();
    groups.sort_unstable_by_key(|entry| entry.1.index);
    let opening = Phase::start("Open", groups.len(), "workspace");
    let inspected: Vec<_> = groups
        .into_par_iter()
        .map(|(root, inputs)| {
            let result = opening.completed(inspect::workspace(&root, inputs.probe));
            (root, inputs.manifests, result)
        })
        .collect();
    drop(opening);
    let workspaces = inspected
        .into_iter()
        .filter_map(|(root, inputs, result)| match result {
            Ok(workspace) => {
                let mut selected = false;
                for input in inputs {
                    if workspace.manifests.contains_key(&input) {
                        selected = true;
                    } else {
                        let error =
                            Report::new(Failure("project is not a member of its workspace"))
                                .attach(root.display().to_string());
                        summary.input_failed(output, &input, &error);
                    }
                }
                selected.then_some(workspace)
            }
            Err(error) => {
                summary.workspace_failed(output, &root, &error);
                None
            }
        })
        .collect();
    unique_destinations(workspaces, output, summary)
}
fn read_list(path: &Path) -> Result<Vec<PathBuf>> {
    let absolute =
        std::path::absolute(path).change_context(Failure("could not resolve project list"))?;
    let contents =
        fs::read_to_string(&absolute).change_context(Failure("could not read project list"))?;
    let base = parent(&absolute)?;
    Ok(contents
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| base.join(line))
        .collect())
}
fn unique_destinations(
    workspaces: Vec<Workspace>,
    output: &Output,
    summary: &mut Summary,
) -> Vec<Workspace> {
    let mut destinations = BTreeMap::<&Path, Vec<(&Path, bool)>>::new();
    for workspace in &workspaces {
        let root = workspace.root_manifest.as_path();
        for manifest in workspace.manifests.keys() {
            destinations
                .entry(manifest)
                .or_default()
                .push((root, false));
        }
        destinations
            .entry(&workspace.lock_destination)
            .or_default()
            .push((root, true));
    }
    let mut conflicts = BTreeSet::new();
    for (path, owners) in destinations.into_iter().filter(|entry| entry.1.len() > 1) {
        let reason = if owners.iter().all(|&(_, lockfile)| lockfile) {
            "workspaces share a Cargo.lock destination"
        } else {
            "workspaces share a project file destination"
        };
        let roots = owners
            .iter()
            .map(|&(root, _)| output.path(root).to_string())
            .collect::<Vec<_>>()
            .join(", ");
        let error = Report::new(Failure(reason))
            .attach(format!("destination: {}", output.path(path)))
            .attach(format!("workspaces: {roots}"));
        for (root, _) in owners {
            if conflicts.insert(root.to_path_buf()) {
                summary.workspace_failed(output, root, &error);
            }
        }
    }
    workspaces
        .into_iter()
        .filter(|workspace| !conflicts.contains(&workspace.root_manifest))
        .collect()
}

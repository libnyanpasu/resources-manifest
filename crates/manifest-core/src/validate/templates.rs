use std::collections::BTreeSet;

use manifest_metadata::{
    RemoteResourceTemplate, ResourceArtifactVersionTemplate, ResourceManifest,
};

use crate::ValidationError;
use crate::scope::{BUILTINS, Scope, URL_COMPONENTS, merge, registry_scope, variables};

/// Collects template errors, reporting each (path, variable) pair once in O(log n).
struct Errors<'a> {
    errors: &'a mut Vec<ValidationError>,
    seen: BTreeSet<(String, String)>,
}

impl Errors<'_> {
    fn push_unique(&mut self, error: ValidationError) {
        if let ValidationError::ResolveVariable { path, variable } = &error
            && !self.seen.insert((path.clone(), variable.clone()))
        {
            return;
        }
        self.errors.push(error);
    }
}

pub(super) fn check(manifest: &ResourceManifest, errors: &mut Vec<ValidationError>) {
    check_all(
        manifest,
        &mut Errors {
            errors,
            seen: BTreeSet::new(),
        },
    );
}

fn check_all(manifest: &ResourceManifest, errors: &mut Errors<'_>) {
    for (resource_id, resource) in &manifest.resources {
        let resource_path = format!("resources.{resource_id}");
        for (index, variant) in resource.variants.iter().enumerate() {
            let variant_path = format!("{resource_path}.variants[{index}]");
            for (platform, artifact) in &variant.artifacts {
                let platform = super::platform_name(*platform);
                let artifact_path = format!("{variant_path}.artifacts.{platform}");
                let mut base = Scope::new();
                merge(
                    &mut base,
                    resource.source.as_ref(),
                    &format!("{resource_path}.source"),
                );
                merge(
                    &mut base,
                    variant.source.as_ref(),
                    &format!("{variant_path}.source"),
                );
                merge(
                    &mut base,
                    artifact.source.as_ref(),
                    &format!("{artifact_path}.source"),
                );
                let mut releases = Vec::new();
                match &artifact.version {
                    ResourceArtifactVersionTemplate::Static {
                        releases: history, ..
                    } => {
                        for (index, release) in history.iter().enumerate() {
                            releases.push((
                                Some(release),
                                format!("{artifact_path}.version.releases[{index}]"),
                            ));
                        }
                    }
                    ResourceArtifactVersionTemplate::Remote {
                        latest, fallback, ..
                    } => {
                        for (name, part) in latest.parts() {
                            let path = match name {
                                Some(name) => {
                                    format!("{artifact_path}.version.latest.parts.{name}.resource")
                                }
                                None => format!("{artifact_path}.version.latest.resource"),
                            };
                            remote(manifest, &part.resource, &base, &path, false, errors);
                        }
                        if let Some(fallback) = fallback {
                            releases.push((
                                Some(fallback),
                                format!("{artifact_path}.version.fallback"),
                            ));
                        }
                        releases.push((None, String::new()));
                    }
                }
                if releases.is_empty() {
                    releases.push((None, String::new()));
                }
                // Releases without source overrides share the base scope, and
                // errors are deduplicated per (path, variable), so that scope is
                // inspected once instead of once per release.
                let mut base_inspected = false;
                for (release, release_path) in releases {
                    let overrides = release
                        .and_then(|release| release.source.as_ref())
                        .is_some_and(|source| !source.is_empty());
                    if !overrides {
                        if base_inspected {
                            continue;
                        }
                        base_inspected = true;
                    }
                    let mut values = base.clone();
                    if let Some(release) = release {
                        merge(
                            &mut values,
                            release.source.as_ref(),
                            &format!("{release_path}.source"),
                        );
                    }
                    let builtins: BTreeSet<_> = BUILTINS.iter().copied().collect();
                    inspect_dependencies(
                        &artifact.artifact,
                        &format!("{artifact_path}.artifact"),
                        &values,
                        &builtins,
                        errors,
                    );
                    if let Some(binary) = &artifact.binary {
                        inspect_dependencies(
                            binary,
                            &format!("{artifact_path}.binary"),
                            &values,
                            &builtins,
                            errors,
                        );
                    }
                    let mut scope = registry_scope(manifest, &resource.registry);
                    scope.extend(values.clone());
                    let mut canonical_builtins = builtins;
                    canonical_builtins.insert("artifact");
                    inspect_scope(&scope, &canonical_builtins, errors);
                    canonical(
                        manifest,
                        &resource.registry,
                        &scope,
                        &canonical_builtins,
                        errors,
                    );
                    if let ResourceArtifactVersionTemplate::Remote {
                        checksum: Some(checksum),
                        ..
                    } = &artifact.version
                    {
                        remote(
                            manifest,
                            &checksum.resource,
                            &values,
                            &format!("{artifact_path}.version.checksum.resource"),
                            true,
                            errors,
                        );
                    }
                }
            }
        }
    }
}

fn remote<'a>(
    manifest: &'a ResourceManifest,
    remote: &'a RemoteResourceTemplate,
    base: &Scope<'a>,
    path: &str,
    has_artifact: bool,
    errors: &mut Errors<'_>,
) {
    let mut scope = registry_scope(manifest, &remote.registry);
    scope.extend(base.clone());
    merge(
        &mut scope,
        remote.source.as_ref(),
        &format!("{path}.source"),
    );
    let mut builtins: BTreeSet<_> = BUILTINS.iter().copied().collect();
    if has_artifact {
        builtins.insert("artifact");
    }
    if let Some(artifact) = &remote.artifact {
        inspect_dependencies(
            artifact,
            &format!("{path}.artifact"),
            &scope,
            &builtins,
            errors,
        );
        builtins.insert("artifact");
    }
    inspect_scope(&scope, &builtins, errors);
    canonical(manifest, &remote.registry, &scope, &builtins, errors);
}

fn canonical(
    manifest: &ResourceManifest,
    registry: &str,
    scope: &Scope<'_>,
    builtins: &BTreeSet<&str>,
    errors: &mut Errors<'_>,
) {
    if let Some(definition) = manifest.registries.get(registry) {
        inspect(
            &definition.url_template,
            &format!("registries.{registry}.url_template"),
            scope,
            builtins,
            errors,
        );
    }
    let mut mirror_builtins = builtins.clone();
    mirror_builtins.extend(URL_COMPONENTS.iter().copied());
    for (id, mirror) in &manifest.mirrors {
        if crate::scope::mirror_allows(mirror, registry) {
            inspect(
                &mirror.url_template,
                &format!("mirrors.{id}.url_template"),
                scope,
                &mirror_builtins,
                errors,
            );
        }
    }
}

fn inspect_scope(scope: &Scope<'_>, builtins: &BTreeSet<&str>, errors: &mut Errors<'_>) {
    for (key, (value, path)) in scope {
        if !builtins.contains(key) {
            inspect(value, path, scope, builtins, errors);
        }
    }
}

fn inspect(
    template: &str,
    path: &str,
    scope: &Scope<'_>,
    builtins: &BTreeSet<&str>,
    errors: &mut Errors<'_>,
) {
    for variable in variables(template) {
        if !scope.contains_key(variable) && !builtins.contains(variable) {
            let error = ValidationError::ResolveVariable {
                path: path.to_owned(),
                variable: variable.to_owned(),
            };
            errors.push_unique(error);
        }
    }
}

fn inspect_dependencies(
    template: &str,
    path: &str,
    scope: &Scope<'_>,
    builtins: &BTreeSet<&str>,
    errors: &mut Errors<'_>,
) {
    let mut pending = vec![(template, path)];
    let mut seen = BTreeSet::new();
    while let Some((template, path)) = pending.pop() {
        inspect(template, path, scope, builtins, errors);
        for variable in variables(template) {
            if !builtins.contains(variable)
                && seen.insert(variable)
                && let Some((value, path)) = scope.get(variable)
            {
                pending.push((value, path));
            }
        }
    }
}

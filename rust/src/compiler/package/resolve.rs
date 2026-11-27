//! PubGrub 负责版本选择和回溯；这里只提供注册表版本及已校验的组件依赖。
use super::*;
use pubgrub::{
    DefaultStringReporter, Dependencies, DependencyProvider, PackageResolutionStatistics,
    PubGrubError, Ranges, Reporter,
};
use std::{
    cell::{Cell, RefCell},
    sync::Arc,
};
use store::{Registry, Store};

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Release {
    version: String,
    sha256: String,
    bytes: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Index {
    format: String,
    name: String,
    versions: Vec<Release>,
}
struct Provider<'a> {
    roots: &'a BTreeMap<String, String>,
    registry: &'a Registry,
    store: &'a Store,
    indexes: RefCell<BTreeMap<String, Arc<BTreeMap<Version, Release>>>>,
    manifests: RefCell<BTreeMap<(String, Version), (Package, Manifest)>>,
    steps: Cell<usize>,
}

pub(super) fn resolve(config: &config::Config, store: &Store, registry: &Registry) -> Result<Lock> {
    let provider = Provider {
        roots: &config.roots,
        registry,
        store,
        indexes: RefCell::new(BTreeMap::new()),
        manifests: RefCell::new(BTreeMap::new()),
        steps: Cell::new(0),
    };
    let selected = pubgrub::resolve(&provider, "<root>".to_owned(), Version::new(0, 0, 0))
        .map_err(|error| match &error {
            PubGrubError::NoSolution(tree) => format!(
                "Package resolution: {}",
                DefaultStringReporter::report(tree)
            ),
            _ => format!(
                "Package resolution: {error}: {}",
                std::error::Error::source(&error).unwrap()
            ),
        })?;
    let manifests = provider.manifests.borrow();
    let mut packages = Vec::new();
    for (name, version) in &selected {
        if name == "<root>" {
            continue;
        }
        let (package, manifest) = &manifests[&(name.clone(), version.clone())];
        let mut package = package.clone();
        package.dependencies = manifest
            .dependencies
            .keys()
            .map(|name| (name.clone(), selected[name].to_string()))
            .collect();
        packages.push(package);
    }
    packages.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Lock {
        external: BTreeMap::new(),
        format: "dever-lock-1".into(),
        registry: config.registry.clone(),
        roots: config.roots.clone(),
        packages,
    })
}
impl Provider<'_> {
    fn index(&self, name: &str) -> Result<Arc<BTreeMap<Version, Release>>> {
        if let Some(index) = self.indexes.borrow().get(name) {
            return Ok(index.clone());
        }
        if self.indexes.borrow().len() >= 256 {
            return Err("Package resolution exceeds 256 indexes".into());
        }
        let index: Index = decode(
            &self
                .registry
                .get(&format!("v1/packages/{name}/index.json"), 1_048_576)?,
        )?;
        if index.format != "dever-package-index-v1" || index.name != name {
            return Err("Package registry index identity differs".into());
        }
        let mut versions = BTreeMap::new();
        for release in index.versions {
            let version: Version = release.version.parse()?;
            if version.to_string() != release.version
                || release.bytes == 0
                || release.bytes > ARCHIVE_LIMIT
                || release.sha256.len() != 64
                || !release
                    .sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("invalid Package release metadata".into());
            }
            if versions.insert(version, release).is_some() {
                return Err("duplicate Package release version".into());
            }
        }
        let versions = Arc::new(versions);
        self.indexes
            .borrow_mut()
            .insert(name.into(), versions.clone());
        Ok(versions)
    }
    fn range(&self, name: &str, requirement: &str) -> Result<Ranges<Version>> {
        let requirement: Range = requirement.parse()?;
        let mut selected = Ranges::empty();
        for version in self
            .index(name)?
            .keys()
            .filter(|v| requirement.satisfies(v))
        {
            selected = selected.union(&Ranges::singleton(version.clone()));
        }
        Ok(selected)
    }
    fn manifest(&self, name: &str, version: &Version) -> Result<Manifest> {
        let key = (name.to_owned(), version.clone());
        if let Some((_, manifest)) = self.manifests.borrow().get(&key) {
            return Ok(manifest.clone());
        }
        let index = self.index(name)?;
        let release = &index[version];
        let mut package = Package {
            name: name.into(),
            version: release.version.clone(),
            sha256: release.sha256.clone(),
            bytes: release.bytes,
            manifest_sha256: String::new(),
            dependencies: BTreeMap::new(),
        };
        let bytes = match self.store.get(&package)? {
            Some(bytes) => bytes,
            None => {
                let bytes = self.registry.get(
                    &format!("v1/packages/{name}/{}.zip", release.version),
                    release.bytes,
                )?;
                store::verify(&bytes, &release.sha256, release.bytes)?;
                self.store.put(&bytes)?;
                bytes
            }
        };
        let mut files = archive::files(&bytes, name)?;
        let (manifest, sha256) = archive::manifest(&mut files, name, &release.version)?;
        package.manifest_sha256 = sha256;
        self.manifests
            .borrow_mut()
            .insert(key, (package, manifest.clone()));
        Ok(manifest)
    }
}
impl DependencyProvider for Provider<'_> {
    type P = String;
    type V = Version;
    type VS = Ranges<Version>;
    type M = String;
    type Err = io::Error;
    type Priority = u32;
    fn prioritize(
        &self,
        _: &String,
        _: &Ranges<Version>,
        statistics: &PackageResolutionStatistics,
    ) -> u32 {
        statistics.conflict_count()
    }
    fn choose_version(
        &self,
        name: &String,
        range: &Ranges<Version>,
    ) -> io::Result<Option<Version>> {
        if name == "<root>" {
            return Ok(Some(Version::new(0, 0, 0)));
        }
        Ok(self
            .index(name)
            .map_err(|error| io::Error::other(error.to_string()))?
            .keys()
            .rev()
            .find(|v| range.contains(v))
            .cloned())
    }
    fn get_dependencies(
        &self,
        name: &String,
        version: &Version,
    ) -> io::Result<Dependencies<String, Ranges<Version>, String>> {
        let result = (|| -> Result<_> {
            let roots = if name == "<root>" {
                self.roots.clone()
            } else {
                self.manifest(name, version)?.dependencies
            };
            let dependencies = roots
                .iter()
                .map(|(name, range)| Ok((name.clone(), self.range(name, range)?)))
                .collect::<Result<_>>()?;
            Ok(Dependencies::Available(dependencies))
        })();
        result.map_err(|error| io::Error::other(error.to_string()))
    }
    fn should_cancel(&self) -> io::Result<()> {
        let steps = self.steps.get() + 1;
        self.steps.set(steps);
        if steps > 100_000 {
            return Err(io::Error::other("Package solver exceeded 100,000 steps"));
        }
        Ok(())
    }
}

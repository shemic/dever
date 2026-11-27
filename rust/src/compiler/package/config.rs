//! 请求与锁分别属于用户和求解结果；读取时拒绝重复 JSON 键，不尝试其他配置来源。
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Requests {
    pub registry: String,
    #[serde(rename = "use")]
    pub requests: Vec<String>,
}
pub(super) struct Config {
    pub before: Vec<u8>,
    pub document: serde_json::Value,
    pub registry: String,
    pub roots: BTreeMap<String, String>,
}
impl Config {
    pub fn read(root: &Path) -> Result<Option<Self>> {
        let Some(before) = optional(&root.join("config/setting.json"))? else {
            return Ok(None);
        };
        let document: serde_json::Value = decode(&before)?;
        let Some(value) = document.get("package") else {
            return Ok(None);
        };
        let requests = Requests::deserialize(value)?;
        store::Registry::new(&requests.registry)?;
        let mut roots = BTreeMap::new();
        for request in requests.requests {
            let (name, range) = request
                .rsplit_once('@')
                .ok_or("Package requires name@version-range")?;
            super::name(name)?;
            range.parse::<Range>()?;
            if roots.insert(name.to_owned(), range.to_owned()).is_some() {
                return Err("duplicate Package root".into());
            }
        }
        Ok(Some(Self {
            before,
            document,
            registry: requests.registry,
            roots,
        }))
    }
    pub fn select(&mut self, operation: &str, specs: &[String]) -> Result<()> {
        if specs.is_empty() && matches!(operation, "add" | "remove") {
            return Err("package add/remove require at least one spec".into());
        }
        let mut seen = BTreeSet::new();
        for spec in specs {
            let (name, range) = spec
                .rsplit_once('@')
                .map_or((spec.as_str(), None), |(name, range)| (name, Some(range)));
            super::name(name)?;
            if !seen.insert(name) {
                return Err("repeated Package spec".into());
            }
            match operation {
                "remove" if range.is_none() => {
                    if self.roots.remove(name).is_none() {
                        return Err(format!("Package {name} is not a root").into());
                    }
                }
                "add" => {
                    let range = range.ok_or("package add requires name@version-range")?;
                    range.parse::<Range>()?;
                    self.roots.insert(name.into(), range.into());
                }
                "update" => {
                    let current = self
                        .roots
                        .get_mut(name)
                        .ok_or("package update requires an existing root")?;
                    if let Some(range) = range {
                        range.parse::<Range>()?;
                        *current = range.into();
                    }
                }
                _ => return Err("package remove accepts names only".into()),
            }
        }
        if operation == "update" && self.roots.is_empty() {
            return Err("package update requires Package roots".into());
        }
        self.document["package"]["use"] = serde_json::json!(
            self.roots
                .iter()
                .map(|(n, r)| format!("{n}@{r}"))
                .collect::<Vec<_>>()
        );
        Ok(())
    }
}

pub(super) fn lock(root: &Path, config: &Config) -> Result<Lock> {
    let bytes = fs::read(root.join("dever.lock"))?;
    let lock: Lock = decode(&bytes)?;
    validate(&lock, config)?;
    Ok(lock)
}
pub(super) fn validate(lock: &Lock, config: &Config) -> Result<()> {
    if lock.format != "dever-lock-1"
        || lock.registry != config.registry
        || lock.roots != config.roots
        || lock.packages.len() > 256
    {
        return Err("dever.lock format, source or roots differ from configuration".into());
    }
    let mut previous = "";
    for package in &lock.packages {
        name(&package.name)?;
        if package.name.as_str() <= previous {
            return Err("Package lock entries must be unique and sorted".into());
        }
        previous = &package.name;
        let version = package.version.parse::<Version>()?;
        if version.to_string() != package.version
            || package.bytes == 0
            || package.bytes > ARCHIVE_LIMIT
        {
            return Err("invalid Package version or archive size".into());
        }
        for digest in [&package.sha256, &package.manifest_sha256] {
            if digest.len() != 64
                || !digest
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err("invalid Package SHA-256".into());
            }
        }
    }
    let positions = lock
        .packages
        .iter()
        .enumerate()
        .map(|(i, p)| (p.name.as_str(), i))
        .collect::<BTreeMap<_, _>>();
    let mut edges = Vec::new();
    for package in &lock.packages {
        let mut dependencies = Vec::new();
        for (name, version) in &package.dependencies {
            let target = *positions
                .get(name.as_str())
                .ok_or("Package lock is missing a dependency")?;
            if lock.packages[target].version != *version {
                return Err("Package dependency version differs from lock".into());
            }
            dependencies.push((
                target,
                crate::syntax::source::Span {
                    source: 0,
                    start: 0,
                    end: 0,
                },
            ));
        }
        edges.push(dependencies);
    }
    let names = lock
        .packages
        .iter()
        .map(|p| p.name.clone())
        .collect::<Vec<_>>();
    if crate::compiler::check::calls::partial_order(&edges, &names, "Package dependency cycle")
        .1
        .is_some()
    {
        return Err("Package dependency cycle".into());
    }
    let mut reached = BTreeSet::new();
    let mut pending = Vec::new();
    for (name, range) in &lock.roots {
        let target = *positions
            .get(name.as_str())
            .ok_or("Package root missing from lock")?;
        if !range
            .parse::<Range>()?
            .satisfies(&lock.packages[target].version.parse()?)
        {
            return Err("Package root version no longer satisfies request".into());
        }
        pending.push(target);
    }
    while let Some(index) = pending.pop() {
        if reached.insert(index) {
            pending.extend(edges[index].iter().map(|(i, _)| *i));
        }
    }
    if reached.len() != lock.packages.len() {
        return Err("Package lock has unreachable entries".into());
    }
    Ok(())
}

//! Resolve only a qualified native dependency closure. The producer signs
//! visibility, component versions, hashes and configuration together. Names
//! or file cache hits never authorize a library substitution.
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::ErrorKind,
    path::Path,
};

type Object = Map<String, Value>;

fn input(root: &Path, name: &str) -> Result<Option<String>> {
    let path = root.join(name);
    let metadata = match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    ensure!(
        metadata.is_file() && path.canonicalize()? == path && metadata.len() <= 1024 * 1024,
        "Expected a bounded regular source file at {name}"
    );
    Ok(Some(fs::read_to_string(path)?))
}

fn insert(map: &mut Object, key: &str, value: Value) -> Result<()> {
    ensure!(map.insert(key.into(), value).is_none(), "Duplicate {key}");
    Ok(())
}

fn config(text: &str) -> Result<Object> {
    let mut settings = Object::new();
    for (line, raw) in text.lines().enumerate() {
        let field = raw.trim();
        let (key, value) = if let Some(key) = field
            .strip_prefix("# ")
            .and_then(|s| s.strip_suffix(" is not set"))
        {
            (key, "n")
        } else if field.is_empty() || field.starts_with('#') {
            continue;
        } else {
            field
                .split_once('=')
                .with_context(|| format!("Invalid sdkconfig.defaults line {}", line + 1))?
        };
        ensure!(
            key.starts_with("CONFIG_")
                && key.len() > 7
                && key
                    .bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
                && !value.is_empty()
                && !value.contains(['\0', '\\', '#']),
            "Unsupported sdkconfig.defaults line {}",
            line + 1
        );
        insert(&mut settings, key, json!(value))?;
    }
    ensure!(
        settings.get("CONFIG_IDF_TARGET") == Some(&json!("\"esp32s3\"")),
        "Expected CONFIG_IDF_TARGET=\"esp32s3\""
    );
    Ok(settings)
}

/// The producer must compare every input against the settings Kconfig
/// actually selected. A silently ignored default cannot qualify a solution.
/// Keys in IDF's build/config/sdkconfig.json have no CONFIG_ prefix.
pub fn verify_config(req: &Value, effective: &Value) -> Result<()> {
    ensure!(
        effective["APP_REPRODUCIBLE_BUILD"] == true && effective["IDF_TARGET"] == "esp32s3",
        "Expected a reproducible ESP32-S3 Full build"
    );
    let options = req["config"]
        .as_object()
        .context("Missing source configuration")?;
    for (key, raw) in options {
        let name = key.strip_prefix("CONFIG_").context("Invalid config key")?;
        let text = raw.as_str().context("Invalid sdkconfig.defaults value")?;
        let expected = match text {
            "y" => Value::Bool(true),
            "n" => Value::Bool(false),
            hex if hex.starts_with("0x") => json!(u64::from_str_radix(&hex[2..], 16)?),
            quoted if quoted.starts_with('"') => json!(serde_json::from_str::<String>(quoted)?),
            _ => json!(text
                .parse::<i64>()
                .with_context(|| format!("Invalid {key}"))?),
        };
        ensure!(
            effective.get(name) == Some(&expected),
            "Missing or overridden Kconfig setting {key} in Full build"
        );
    }
    Ok(())
}

/// Compare the producer's actual IDF project_description.build_component_info
/// to current declarations before signing a recipe. IDF resolves component
/// aliases and adds the manifest's simple requirements to main's private list.
pub fn verify_graph(req: &Value, components: &Value) -> Result<()> {
    let graph = components
        .as_object()
        .context("Missing Full component graph")?;
    let managed = req["managed"]
        .as_object()
        .context("Missing managed requirements")?;
    check_lock(&req["lock"], managed)?;
    let locked = req["lock"]["dependencies"]
        .as_object()
        .context("Missing lock entries")?;
    let mut aliases = BTreeMap::new();
    let mut edges = BTreeSet::new();
    for (id, entry) in locked {
        if id == "idf" {
            continue;
        }
        let short = id
            .split_once('/')
            .context("Expected a namespaced package")?
            .1;
        let full = id.replace('/', "__");
        ensure!(
            !id.contains("__")
                && !graph.contains_key(short)
                && graph.contains_key(&full)
                && aliases.insert(short, full.clone()).is_none(),
            "Missing or ambiguous Full component {id}"
        );
        if managed.contains_key(id) {
            edges.insert(("main".to_owned(), "private".to_owned(), full.clone()));
        }
        for edge in entry["dependencies"]
            .as_array()
            .context("Missing dependency edges")?
        {
            let to = edge["name"].as_str().context("Missing dependency name")?;
            if to != "idf" {
                let visibility = edge["require"]
                    .as_str()
                    .context("Missing edge visibility")?;
                edges.insert((full.clone(), visibility.to_owned(), to.replace('/', "__")));
            }
        }
    }
    for (name, component) in graph {
        ensure!(
            !name.contains("__") || aliases.values().any(|alias| alias == name),
            "Unqualified managed component {name}"
        );
        for (key, visibility) in [("reqs", "public"), ("priv_reqs", "private")] {
            let deps = component[key]
                .as_array()
                .with_context(|| format!("Missing {name}.{key}"))?;
            for dep in deps {
                ensure!(
                    dep.as_str().is_some_and(|n| graph.contains_key(n)),
                    "Unresolved Full edge {name} -> {dep}"
                );
            }
            let managed_key = format!("managed_{key}");
            for dep in component[&managed_key]
                .as_array()
                .context("Missing Full managed edges")?
            {
                let to = dep.as_str().context("Invalid managed edge")?;
                ensure!(
                    deps.contains(dep)
                        && edges.remove(&(name.clone(), visibility.to_owned(), to.to_owned())),
                    "Unmatched {visibility} managed edge {name} -> {to}"
                );
            }
        }
    }
    ensure!(
        edges.is_empty(),
        "Missing managed edges in Full graph: {edges:?}"
    );
    for (name, key, decl) in [
        ("main", "reqs", "requires"),
        ("main", "priv_reqs", "priv_requires"),
        ("bsp", "reqs", "bsp_requires"),
    ] {
        let mut expected = Vec::new();
        for dep in req[decl]
            .as_array()
            .context("Missing CMake component list")?
        {
            let short = dep.as_str().context("Invalid CMake component")?;
            expected.push(aliases.get(short).map_or(short, String::as_str));
        }
        if key == "priv_reqs" {
            for dep in components[name]["managed_priv_reqs"]
                .as_array()
                .context("Missing private dependencies")?
            {
                let full = dep.as_str().context("Invalid private dependency")?;
                if !expected.contains(&full) {
                    expected.push(full);
                }
            }
        }
        ensure!(
            components[name][key] == json!(expected),
            "Full {name} dependencies differ from {decl}"
        );
    }
    ensure!(
        components["bsp"]["priv_reqs"] == json!([]),
        "Unexpected BSP private requirements"
    );
    Ok(())
}

// Stable ESP component releases include a numeric revision, e.g. 1.7.19~2.
// Refuse prereleases, unions, wildcards and unsupported version operators.
type Version = [u64; 4];

fn version(text: &str, partial: bool) -> Result<Version> {
    let number = |digits: &str| -> Result<u64> {
        ensure!(
            (digits == "0" || !digits.starts_with('0'))
                && digits.bytes().all(|b| b.is_ascii_digit()),
            "Invalid release version"
        );
        Ok(digits.parse()?)
    };
    let (base, revision) = text.split_once('~').unwrap_or((text, "0"));
    let mut parts = base.split('.');
    let major = number(parts.next().unwrap_or_default())?;
    let minor = number(parts.next().context("Missing minor version")?)?;
    let patch = match parts.next() {
        Some(p) => number(p)?,
        None if partial && !text.contains('~') => 0,
        None => bail!("Missing patch version"),
    };
    ensure!(parts.next().is_none(), "Invalid component version");
    Ok([major, minor, patch, number(revision)?])
}

fn satisfies(value: Version, constraint: &str) -> Result<bool> {
    let spec = constraint.trim_start_matches(['^', '~', '>', '=']);
    let op = &constraint[..constraint.len() - spec.len()];
    let min = version(spec, op == ">=")?;
    Ok(match op {
        "" | "=" | "==" => value == min,
        ">=" => value >= min,
        "~" => value >= min && value[..2] == min[..2],
        "^" => {
            let n = if min[0] > 0 {
                1
            } else if min[1] > 0 {
                2
            } else {
                3
            };
            value >= min && value[..n] == min[..n]
        }
        _ => bail!("Unsupported component constraint"),
    })
}

fn scalar(text: &str) -> &str {
    for quote in ['\'', '"'] {
        if let Some(s) = text.strip_prefix(quote).and_then(|s| s.strip_suffix(quote)) {
            return s;
        }
    }
    text
}

fn manifest(text: &str) -> Result<Object> {
    let mut lines = text
        .lines()
        .map(str::trim_end)
        .filter(|s| !s.is_empty() && !s.trim_start().starts_with('#'));
    let first = lines.next();
    let mut managed = Object::new();
    if first == Some("dependencies: {}") && lines.next().is_none() {
        return Ok(managed);
    }
    ensure!(
        first == Some("dependencies:"),
        "Expected a component dependency mapping"
    );
    for line in lines {
        let (name, spec) = line
            .strip_prefix("  ")
            .and_then(|s| s.split_once(": "))
            .context("Only literal registry version constraints are supported")?;
        let spec = scalar(spec.trim());
        package_name(name)?;
        satisfies([0; 4], spec)
            .with_context(|| format!("Unsupported version constraint for {name}"))?;
        insert(&mut managed, name, json!(spec))?;
    }
    ensure!(
        !managed.is_empty(),
        "Use dependencies: {{}} for an empty manifest"
    );
    Ok(managed)
}

fn package_name(name: &str) -> Result<()> {
    let valid = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
    };
    ensure!(
        name == "idf"
            || name
                .split_once('/')
                .is_some_and(|(ns, p)| valid(ns) && valid(p)),
        "Invalid registry package name"
    );
    Ok(())
}

// Accept the component manager's v3 emitted lock grammar only. Reject
// unconsumed fields, ambiguous YAML syntax, alternate sources and overrides.
struct LockLines<'a>(std::iter::Peekable<std::str::Lines<'a>>);

impl<'a> LockLines<'a> {
    fn starts(&mut self, prefix: &str) -> bool {
        self.0.peek().is_some_and(|s| s.starts_with(prefix))
    }

    fn take(&mut self, prefix: &str) -> Result<&'a str> {
        self.0
            .next()
            .and_then(|s| s.strip_prefix(prefix))
            .with_context(|| format!("Expected {prefix} in dependencies.lock"))
    }

    fn expect(&mut self, line: &str) -> Result<()> {
        ensure!(
            self.take(line)?.is_empty(),
            "Unsupported dependencies.lock entry for {line}"
        );
        Ok(())
    }
}

fn native_lock(text: &str) -> Result<Value> {
    let mut lines = LockLines(text.lines().peekable());
    lines.expect("dependencies:")?;
    let mut deps = Object::new();
    while lines.starts("  ") {
        let name = lines
            .take("  ")?
            .strip_suffix(':')
            .context("Expected component name")?;
        package_name(name)?;
        let mut entry = json!({});
        if name != "idf" {
            entry["component_hash"] = json!(lines.take("    component_hash: ")?);
            let mut edges = vec![];
            if lines.starts("    dependencies:") {
                lines.expect("    dependencies:")?;
                while lines.starts("    - name: ") {
                    let to = lines.take("    - name: ")?;
                    let mut edge = json!({"name":to});
                    if lines.starts("      registry_url: ") {
                        edge["registry_url"] = json!(lines.take("      registry_url: ")?);
                    }
                    edge["require"] = json!(lines.take("      require: ")?);
                    edge["version"] = json!(scalar(lines.take("      version: ")?));
                    edges.push(edge);
                }
                ensure!(!edges.is_empty(), "Missing dependency edges for {name}");
            }
            entry["dependencies"] = json!(edges);
        }
        lines.expect("    source:")?;
        if name == "idf" {
            lines.expect("      type: idf")?;
            entry["source"] = json!({"type":"idf"});
        } else {
            let url = lines.take("      registry_url: ")?;
            lines.expect("      type: service")?;
            entry["source"] = json!({"type":"service","registry_url":url});
        }
        entry["version"] = json!(scalar(lines.take("    version: ")?));
        insert(&mut deps, name, entry)?;
    }
    let mut direct = vec![];
    // IDF Component Manager omits the empty direct list on IDF-only builds.
    if lines.starts("direct_dependencies: []") {
        lines.expect("direct_dependencies: []")?;
    } else if lines.starts("direct_dependencies:") {
        lines.expect("direct_dependencies:")?;
        while lines.starts("- ") {
            direct.push(lines.take("- ")?);
        }
        ensure!(
            !direct.is_empty(),
            "Empty dependencies.lock direct_dependencies"
        );
    }
    let hash = lines.take("manifest_hash: ")?;
    lines.expect("target: esp32s3")?;
    lines.expect("version: 3.0.0")?;
    ensure!(
        lines.0.next().is_none(),
        "Unexpected dependencies.lock fields"
    );
    Ok(
        json!({"dependencies":deps,"direct_dependencies":direct,"manifest_hash":hash,"target":"esp32s3","version":"3.0.0"}),
    )
}

fn digest(value: &Value) -> bool {
    value.as_str().is_some_and(|s| {
        s.len() == 64
            && s.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}

fn registry(value: &Value) -> bool {
    matches!(
        value.as_str(),
        Some("https://components.espressif.com" | "https://components.espressif.com/")
    )
}

fn check_version(deps: &Value, name: &str, spec: &Value) -> Result<Version> {
    let resolved = deps[name]["version"]
        .as_str()
        .with_context(|| format!("Missing locked component {name}"))?;
    let release = version(resolved, false)?;
    let constraint = spec.as_str().context("Missing component constraint")?;
    ensure!(
        satisfies(release, constraint)?,
        "{name} {resolved} does not satisfy {constraint}"
    );
    Ok(release)
}

// Validate every edge, including cycles and transitive IDF constraints.
// The component manager's manifest digest is authenticated by comparing
// the complete consumer lock and declarations with the producer's witness.
fn check_lock(lock: &Value, managed: &Object) -> Result<()> {
    ensure!(
        lock["target"] == "esp32s3" && lock["version"] == "3.0.0" && digest(&lock["manifest_hash"]),
        "Invalid dependencies.lock target, format or manifest_hash"
    );
    let deps = &lock["dependencies"];
    ensure!(
        deps["idf"]["version"] == "6.0.2" && deps["idf"]["source"] == json!({"type":"idf"}),
        "Expected ESP-IDF 6.0.2 lock"
    );
    let direct = lock["direct_dependencies"]
        .as_array()
        .context("Missing direct_dependencies")?;
    let names = direct
        .iter()
        .map(|d| d.as_str().context("Invalid direct component"))
        .collect::<Result<BTreeSet<_>>>()?;
    ensure!(
        direct.len() == names.len() && names.into_iter().eq(managed.keys().map(String::as_str)),
        "dependencies.lock direct_dependencies differ from main/idf_component.yml"
    );
    let mut pending = Vec::new();
    for (name, spec) in managed {
        package_name(name)?;
        check_version(deps, name, spec)?;
        pending.push(name.as_str());
    }
    let mut visited = BTreeSet::from(["idf"]);
    while let Some(name) = pending.pop() {
        if !visited.insert(name) {
            continue;
        }
        let entry = &deps[name];
        ensure!(
            digest(&entry["component_hash"]),
            "Invalid component_hash for {name}"
        );
        ensure!(
            entry["source"]["type"] == "service" && registry(&entry["source"]["registry_url"]),
            "Unexpected registry source for {name}"
        );
        let mut seen = BTreeSet::new();
        for edge in entry["dependencies"]
            .as_array()
            .context("Missing component edges")?
        {
            let to = edge["name"].as_str().context("Missing dependency name")?;
            package_name(to)?;
            ensure!(
                seen.insert(to) && matches!(edge["require"].as_str(), Some("public" | "private")),
                "Invalid or duplicate dependency {name} -> {to}"
            );
            ensure!(
                edge.get("registry_url").is_none_or(registry),
                "Unexpected registry URL for {to}"
            );
            check_version(deps, to, &edge["version"])?;
            pending.push(to);
        }
    }
    ensure!(
        deps.as_object().context("Missing lock dependencies")?.len() == visited.len(),
        "Unreachable components in dependencies.lock"
    );
    Ok(())
}

/// Read the native declarations. Keep local paths, application names and
/// source hashes out of the compatibility key. Preserve CMake dependency
/// order, since it can affect header lookup and native linker ordering.
pub fn requirements(scan: &Value) -> Result<Value> {
    let project = Path::new(scan["project"].as_str().context("Missing project path")?);
    let bsp = Path::new(scan["bsp"].as_str().context("Missing BSP path")?);
    let defaults = input(project, "sdkconfig.defaults")?.context("Missing sdkconfig.defaults")?;
    ensure!(
        input(project, "sdkconfig.defaults.esp32s3")?.is_none(),
        "Unsupported sdkconfig.defaults.esp32s3 override"
    );
    let config = config(&defaults)?;
    let main =
        input(project, "main/idf_component.yml")?.context("Missing main/idf_component.yml")?;
    let managed = manifest(&main).context("Invalid main/idf_component.yml")?;
    let board = input(bsp, "idf_component.yml")?.context("Missing BSP idf_component.yml")?;
    ensure!(
        manifest(&board)?.is_empty(),
        "BSP managed dependencies unsupported"
    );
    let lock = input(project, "dependencies.lock")?
        .as_deref()
        .map(native_lock)
        .transpose()?;
    if let Some(lock) = &lock {
        check_lock(lock, &managed)?;
    }
    let mut req = json!({"target":scan["target"],"config":config,"managed":managed,"lock":lock});
    ensure!(
        req["target"]
            .as_str()
            .is_some_and(|s| s.starts_with("esp-idf/")),
        "Missing ESP-IDF target"
    );
    for key in ["requires", "bsp_requires", "priv_requires"] {
        if key == "priv_requires" && scan.get(key).is_none() {
            req[key] = json!([]);
            continue;
        }
        let names = scan[key]
            .as_array()
            .with_context(|| format!("Missing {key}"))?;
        let mut seen = BTreeSet::new();
        for name in names {
            ensure!(
                seen.insert(name.as_str().context("Invalid component name")?),
                "Duplicate component in {key}"
            );
        }
        req[key] = scan[key].clone();
    }
    Ok(req)
}

fn compatible(req: &Value, witness: &Value) -> Result<Vec<Version>> {
    ensure!(req["target"] == witness["target"], "Target mismatch");
    for key in ["requires", "bsp_requires", "priv_requires"] {
        if req[key] != witness[key] {
            let wanted = req[key]
                .as_array()
                .context("Missing declared requirements")?;
            let offered = witness[key]
                .as_array()
                .context("Missing component witness")?;
            if let Some(name) = wanted.iter().find(|s| !offered.contains(s)) {
                bail!("No qualified {key} dependency {name}");
            }
            bail!("Unmatched {key} component set or order");
        }
    }
    for key in ["config", "managed"] {
        let wanted = req[key]
            .as_object()
            .context("Missing requested declarations")?;
        let offered = witness[key]
            .as_object()
            .context("Missing qualified declarations")?;
        for name in wanted.keys().chain(offered.keys()) {
            ensure!(
                wanted.contains_key(name) && offered.contains_key(name),
                "Unmatched {key} entry {name}"
            );
            if key == "config" || !req["lock"].is_null() {
                ensure!(
                    wanted[name] == offered[name],
                    "Unmatched {key} declaration {name}"
                );
            }
        }
    }
    let lock = &witness["lock"];
    ensure!(!lock.is_null(), "Missing signed native lock");
    check_lock(
        lock,
        witness["managed"]
            .as_object()
            .context("Missing managed components")?,
    )?;
    if !req["lock"].is_null() {
        ensure!(
            req["lock"] == *lock,
            "dependencies.lock differs from signed versions, hashes or native graph"
        );
    }
    req["managed"]
        .as_object()
        .context("Missing managed components")?
        .iter()
        .map(|(name, spec)| check_version(&lock["dependencies"], name, spec))
        .collect()
}

/// Select the highest qualified direct version tuple in package-name order.
/// A tie uses the signed catalog order. Never merge incompatible solutions.
pub fn resolve(req: &Value, solutions: &Value) -> Result<Value> {
    let mut selected: Option<(Vec<Version>, &Value)> = None;
    let mut reasons = BTreeSet::new();
    let candidates = solutions
        .as_array()
        .context("Invalid signed solution catalog")?;
    ensure!(!candidates.is_empty(), "Empty signed solution catalog");
    for solution in candidates {
        match compatible(req, &solution["requirements"]) {
            Ok(rank) if selected.as_ref().is_none_or(|(best, _)| rank > *best) => {
                selected = Some((rank, solution));
            }
            Ok(_) => {}
            Err(e) => {
                reasons.insert(e.to_string());
            }
        }
    }
    if let Some((_, solution)) = selected {
        return Ok(solution.clone());
    }
    bail!(
        "No compatible signed Lite solution. {}",
        reasons.into_iter().take(8).collect::<Vec<_>>().join(" | ")
    )
}

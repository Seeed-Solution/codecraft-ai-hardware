//! Discover potential Lite profiles from the local catalog. Only capture
//! proves replay, and only an authenticated registry can report availability.
use crate::{catalog::Catalog, firmware, lite_kit::schema, platform, util::*};
use anyhow::{ensure, Result};
use serde_json::json;
use std::{collections::BTreeSet, path::Path};

pub fn list(root: &Path, target: Option<&str>, interfaces: &[String]) -> Result<J> {
    let catalog = Catalog::load(root)?;
    if let Some(id) = target {
        catalog.target(id)?;
    }
    let mut profiles = vec![];
    let mut rejected = vec![];
    let mut names = BTreeSet::new();
    let required: BTreeSet<_> = interfaces.iter().map(String::as_str).collect();
    ensure!(!required.contains(""), "Empty interface name");
    for (id, manifest) in &catalog.targets {
        if target.is_some_and(|filter| filter != id) {
            continue;
        }
        let adapter = platform::adapter(s(&manifest["platform"])?)?;
        let board = s(&manifest["device"])?;
        // Use the same cases and projected inputs as native exports, including
        // every variant even when a build default is declared.
        for (example, variant) in firmware::selection(manifest)? {
            let variant = variant.as_deref();
            let selected = catalog.selected(id, Some(&example), variant)?;
            let inputs = catalog.graph(&selected)?;
            let profile = match variant {
                Some(v) => format!("{board}--{v}--{example}"),
                None => format!("{board}--{example}"),
            };
            let mut row = json!({"target":id, "example":example, "variant":variant});
            if !required.is_empty() {
                // Filter the exported example, not the board-wide union. A display
                // example and a separate sensor example cannot be linked together.
                let available = arr(&selected["interfaces"])?
                    .iter()
                    .map(|item| s(&item["id"]))
                    .collect::<Result<BTreeSet<_>>>()?;
                let missing: Vec<_> = required.difference(&available).copied().collect();
                row["interfaces"] = json!(available);
                if !missing.is_empty() {
                    row["reason"] = json!("Required interfaces missing from this profile");
                    row["missing_interfaces"] = json!(missing);
                    rejected.push(row);
                    continue;
                }
            }
            let eligible = adapter
                .lite_candidate(&selected, &inputs)
                .and_then(|()| schema::check_identity(&profile, id, &example, variant, false));
            if let Err(reason) = eligible {
                row["reason"] = json!(reason.to_string());
                rejected.push(row);
                continue;
            }
            ensure!(
                names.insert(profile.to_ascii_lowercase()),
                "Ambiguous Lite kit profile name: {profile}"
            );
            row["profile"] = json!(profile);
            profiles.push(row);
        }
    }
    Ok(json!({
        "status":"passed", "profiles":profiles, "rejected":rejected,
        "device_verification":"not_run"
    }))
}

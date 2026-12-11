//! Whole-program Web splitting using the splitter shared with cargo-leptos.
use std::fs;
use std::path::Path;
use std::process::Command;

use crate::Result;
use crate::project::Project;

const DIRECTORY: &str = "__glory_split";
const LOADER: &str = "./__wasm_split.______________________.js";

pub fn check_assets(stage: &Path) -> Result<()> {
    if stage.join(DIRECTORY).exists() {
        return Err(format!(
            "application assets collide with reserved {DIRECTORY}"
        ));
    }
    Ok(())
}

pub fn build(
    project: &Project,
    artifact: &Path,
    bindgen: &Path,
    optimizer: Option<&Path>,
    stage: &Path,
) -> Result<()> {
    let stem = artifact
        .file_stem()
        .and_then(|stem| stem.to_str())
        .ok_or("WASM artifact has no UTF-8 name")?;
    let entry = format!("{stem}.js");
    let declarations = format!("{stem}.d.ts");
    for name in [entry.as_str(), declarations.as_str(), "glory-build.json"] {
        if stage.join(name).exists() {
            return Err(format!("application assets collide with generated {name}"));
        }
    }

    let directory = stage.join(DIRECTORY);
    let payload = directory.join("pending");
    let primary = payload.join("__glory_linked.wasm");
    let input = fs::read(artifact).map_err(|error| error.to_string())?;
    let main_module = format!("./{entry}");
    let mut options = wasm_split_cli_support::Options::new(&input);
    options.output_dir = &payload;
    options.main_out_path = &primary;
    options.main_module = &main_module;
    options.link_name = LOADER;
    let split = wasm_split_cli_support::transform(options)
        .map_err(|error| format!("split WebAssembly: {error:#}"))?;
    if split.prefetch_map.is_empty() || split.split_modules.is_empty() {
        return Err("--split found no WASM split points in this application".into());
    }

    let mut command = Command::new(bindgen);
    command
        .arg(&primary)
        .args(["--target", "web", "--keep-lld-exports", "--no-demangle"])
        .args(["--out-name", stem, "--out-dir"])
        .arg(&payload);
    project.paths.apply(&mut command);
    project.status(&mut command)?;
    fs::remove_file(primary).map_err(|error| error.to_string())?;
    if let Some(optimizer) = optimizer {
        crate::wasm_opt::optimize(project, optimizer, &payload)?;
    }

    let mut files = Vec::new();
    crate::build::hash_files(&payload, &payload, &mut files)?;
    files.sort_by(|left, right| left["path"].as_str().cmp(&right["path"].as_str()));
    let manifest = serde_json::to_vec(&files).map_err(|error| error.to_string())?;
    let revision = crate::project::sha256(manifest);
    fs::rename(&payload, directory.join(&revision)).map_err(|error| error.to_string())?;

    let module = format!("./{DIRECTORY}/{revision}/{entry}");
    let module = serde_json::to_string(&module).map_err(|error| error.to_string())?;
    let shim = format!("export {{ default }} from {module};\nexport * from {module};\n");
    fs::write(stage.join(entry), &shim).map_err(|error| error.to_string())?;
    fs::write(stage.join(declarations), shim).map_err(|error| error.to_string())
}

/// Keep files needed by pages that loaded an earlier entry module. The caller
/// holds the Web publication lock through the subsequent directory swap.
pub fn retain_published(previous: &Path, stage: &Path) -> Result<()> {
    if fs::symlink_metadata(previous).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return Err("published Web output is a symlink".into());
    }
    let published = previous.join(DIRECTORY);
    let metadata = match fs::symlink_metadata(&published) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.to_string()),
    };
    if !metadata.is_dir() {
        return Err(format!("invalid published {DIRECTORY} directory"));
    }
    let destination = stage.join(DIRECTORY);
    for entry in fs::read_dir(published).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let name = entry.file_name();
        if !entry
            .file_type()
            .map_err(|error| error.to_string())?
            .is_dir()
            || !name.to_str().is_some_and(|name| {
                name.len() == 64
                    && name
                        .bytes()
                        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
            })
        {
            return Err(format!("invalid published split revision {name:?}"));
        }
        let target = destination.join(name);
        if !target.exists() {
            crate::build::copy_contents(&entry.path(), &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::Scratch;

    #[test]
    fn published_versions_survive_a_later_build() {
        let scratch = Scratch::new();
        let old = "a".repeat(64);
        let current = "b".repeat(64);
        scratch.write(
            &format!("previous/{DIRECTORY}/{old}/split_report.wasm"),
            "old",
        );
        scratch.write(
            &format!("stage/{DIRECTORY}/{current}/split_report.wasm"),
            "current",
        );
        let stage = scratch.0.join("stage");
        let previous = scratch.0.join("previous");
        retain_published(&previous, &stage).unwrap();
        retain_published(&previous, &stage).unwrap();
        for (revision, contents) in [(&old, "old"), (&current, "current")] {
            assert_eq!(
                fs::read_to_string(
                    stage
                        .join(DIRECTORY)
                        .join(revision)
                        .join("split_report.wasm")
                )
                .unwrap(),
                contents,
            );
        }
        assert!(check_assets(&stage).is_err());
    }
}

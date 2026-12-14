//! Downloaded AI models as one row each, adapted from Purge's `AIModelScanner` and
//! `AIModelScanPolicy` (https://github.com/jithin-sabu/purge-app, commit
//! 7ef669531addc5e8992104895dac23949c2b685f; MIT License, Copyright (c) 2026 Jithin Sabu).
//! Only model stores the Large Files walk meets inside the folder the user chose are read;
//! Purge's default home locations and loose-weight sweep are not.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use walkdir::WalkDir;

/// One model: what its row shows, and the one path that moves to Trash.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ModelUnit {
    pub path: PathBuf,
    pub name: String,
    /// The app or library that downloaded it ("LM Studio"), a product name.
    pub source: &'static str,
    /// Logical bytes, like every other Large Files row.
    pub size: u64,
    pub last_used: SystemTime,
    /// `path` is the whole model. Ollama blobs can back other models and Draw Things
    /// keeps most of a model beside it, so those rows are counted, never offered.
    pub removable: bool,
}

const WEIGHT_FILE_EXTENSIONS: [&str; 7] =
    ["gguf", "safetensors", "onnx", "pt", "pth", "ckpt", "tdict"];
const WEIGHT_BUNDLE_EXTENSIONS: [&str; 2] = ["mlmodelc", "mlpackage"];
const MODEL_FOLDER_MARKERS: [&str; 2] = ["config.json", "model_index.json"];
/// Jan's `huggingface.co/<org>/<repo>/` is the deepest known store layout.
const FOLDER_STORE_MAX_DEPTH: usize = 4;
const WEIGHT_COMPANION_SUFFIX: &str = "-tensordata";

fn extension(name: &str) -> String {
    Path::new(name)
        .extension()
        .map(|ext| ext.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

/// Inside a store any `.bin` is weights, since the store holds nothing else.
fn is_weight_file(name: &str) -> bool {
    let ext = extension(name);
    WEIGHT_FILE_EXTENSIONS.contains(&ext.as_str()) || ext == "bin"
}

fn is_weight_bundle(name: &str) -> bool {
    WEIGHT_BUNDLE_EXTENSIONS.contains(&extension(name).as_str())
}

/// Visible entries, links left out: a link is not a model, and following one could leave the store.
fn children(folder: &Path) -> Vec<(PathBuf, String, bool)> {
    let mut entries: Vec<_> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let kind = entry.file_type().ok()?;
            (!name.starts_with('.') && !kind.is_symlink() && (kind.is_dir() || kind.is_file()))
                .then(|| (entry.path(), name, kind.is_dir()))
        })
        .collect();
    entries.sort_by(|left, right| left.1.cmp(&right.1));
    entries
}

/// A Core ML bundle, or a folder that directly holds weights, a bundle or a model marker.
/// A folder of only plain folders is a namespace, like LM Studio's publisher folder.
fn is_model_folder(folder: &Path, name: &str) -> bool {
    is_weight_bundle(name)
        || children(folder).iter().any(|(_, child, is_dir)| {
            if *is_dir {
                is_weight_bundle(child)
            } else {
                is_weight_file(child) || MODEL_FOLDER_MARKERS.contains(&child.as_str())
            }
        })
}

/// Logical bytes and the latest use under `path`, links not followed; nil when cancelled.
fn measure(path: &Path, should_cancel: &mut impl FnMut() -> bool) -> Option<(u64, SystemTime)> {
    let mut size = 0_u64;
    let mut last_used = SystemTime::UNIX_EPOCH;
    for entry in WalkDir::new(path).follow_links(false).into_iter().flatten() {
        if should_cancel() {
            return None;
        }
        if !entry.file_type().is_file() {
            continue;
        }
        if let Ok(metadata) = entry.metadata() {
            size = size.saturating_add(metadata.len());
            let touched = metadata
                .accessed()
                .unwrap_or(SystemTime::UNIX_EPOCH)
                .max(metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH));
            last_used = last_used.max(touched);
        }
    }
    Some((size, last_used))
}

/// The models in one store the walk summarized; nil when cancelled.
pub(crate) fn model_units(
    store: &Path,
    source: &'static str,
    should_cancel: &mut impl FnMut() -> bool,
) -> Option<Vec<ModelUnit>> {
    if std::fs::symlink_metadata(store.join("manifests")).is_ok_and(|meta| meta.is_dir()) {
        return ollama_models(store, source, should_cancel);
    }
    let mut models = Vec::new();
    if store.file_name().is_some_and(|name| name == "hub") {
        // `models--<org>--<name>`: snapshots link into the model's own blobs, so the folder
        // is the unit and sizing it counts each blob once. Datasets and spaces are not models.
        for (path, name, is_dir) in children(store) {
            let Some(model) = name.strip_prefix("models--").filter(|_| is_dir) else {
                continue;
            };
            let (size, last_used) = measure(&path, should_cancel)?;
            if size > 0 {
                models.push(ModelUnit {
                    path,
                    name: model.replace("--", "/"),
                    source,
                    size,
                    last_used,
                    removable: true,
                });
            }
        }
        return Some(models);
    }
    collect_folder_models(store, &[], source, &mut models, should_cancel)?;
    Some(models)
}

/// A weight file straight under the root is a model (GPT4All, Whisper); below it, the first
/// model folder on the way down is, no deeper than `FOLDER_STORE_MAX_DEPTH`.
fn collect_folder_models(
    folder: &Path,
    relative: &[String],
    source: &'static str,
    models: &mut Vec<ModelUnit>,
    should_cancel: &mut impl FnMut() -> bool,
) -> Option<()> {
    let entries = children(folder);
    if relative.is_empty() {
        for (path, name, is_dir) in &entries {
            if *is_dir || !is_weight_file(name) {
                continue;
            }
            let (mut size, mut last_used) = measure(path, should_cancel)?;
            // Draw Things' `<name>.ckpt-tensordata` holds most of the model.
            let companion = (extension(name) == "ckpt")
                .then(|| format!("{name}{WEIGHT_COMPANION_SUFFIX}"))
                .filter(|companion| {
                    entries
                        .iter()
                        .any(|(_, other, dir)| !dir && other == companion)
                });
            if let Some(companion) = &companion {
                let (more, used) = measure(&folder.join(companion), should_cancel)?;
                size = size.saturating_add(more);
                last_used = last_used.max(used);
            }
            if size > 0 {
                models.push(ModelUnit {
                    path: path.clone(),
                    name: name.clone(),
                    source,
                    size,
                    last_used,
                    removable: companion.is_none(),
                });
            }
        }
    }
    for (path, name, is_dir) in entries {
        if !is_dir {
            continue;
        }
        let mut below: Vec<String> = relative.to_vec();
        below.push(name.clone());
        if is_model_folder(&path, &name) {
            let (size, last_used) = measure(&path, should_cancel)?;
            if size == 0 {
                continue;
            }
            // Jan files Hub downloads under `huggingface.co/<org>/<repo>`.
            if below.len() > 1 && below[0] == "huggingface.co" {
                below.remove(0);
            }
            models.push(ModelUnit {
                path,
                name: below.join("/"),
                source,
                size,
                last_used,
                removable: true,
            });
        } else if below.len() < FOLDER_STORE_MAX_DEPTH {
            collect_folder_models(&path, &below, source, models, should_cancel)?;
        }
    }
    Some(())
}

/// Ollama: a model is a manifest plus the blobs it names. Only blobs no other manifest
/// names count toward its size, and it is never offered: removing it is Ollama's job.
fn ollama_models(
    store: &Path,
    source: &'static str,
    should_cancel: &mut impl FnMut() -> bool,
) -> Option<Vec<ModelUnit>> {
    #[derive(serde::Deserialize)]
    struct Layer {
        digest: String,
    }
    #[derive(serde::Deserialize)]
    struct Manifest {
        config: Option<Layer>,
        layers: Vec<Layer>,
    }
    let manifests = store.join("manifests");
    let mut parsed = Vec::new();
    let mut references: HashMap<String, usize> = HashMap::new();
    for entry in WalkDir::new(&manifests)
        .follow_links(false)
        .into_iter()
        .flatten()
    {
        if should_cancel() {
            return None;
        }
        if !entry.file_type().is_file() || entry.file_name() == ".DS_Store" {
            continue;
        }
        let Some(manifest) = std::fs::read(entry.path())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Manifest>(&bytes).ok())
        else {
            continue;
        };
        let mut digests: Vec<String> = manifest
            .layers
            .into_iter()
            .chain(manifest.config)
            .map(|layer| layer.digest)
            .collect();
        digests.sort();
        digests.dedup();
        for digest in &digests {
            *references.entry(digest.clone()).or_default() += 1;
        }
        parsed.push((entry.path().to_path_buf(), digests));
    }
    let mut models = Vec::new();
    for (manifest, digests) in parsed {
        let mut size = 0_u64;
        let mut last_used = SystemTime::UNIX_EPOCH;
        for digest in &digests {
            let blob = store.join("blobs").join(digest.replace(':', "-"));
            let Ok(metadata) = std::fs::symlink_metadata(&blob) else {
                continue;
            };
            let touched = metadata
                .accessed()
                .unwrap_or(SystemTime::UNIX_EPOCH)
                .max(metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH));
            last_used = last_used.max(touched);
            if references.get(digest) == Some(&1) {
                size = size.saturating_add(metadata.len());
            }
        }
        if size > 0 {
            models.push(ModelUnit {
                name: ollama_model_name(&manifests, &manifest),
                path: manifest,
                source,
                size,
                last_used,
                removable: false,
            });
        }
    }
    Some(models)
}

/// `manifests/registry.ollama.ai/library/gemma4/latest` reads back as `gemma4:latest`.
fn ollama_model_name(manifests: &Path, manifest: &Path) -> String {
    let parts: Vec<String> = manifest
        .strip_prefix(manifests)
        .map(|relative| {
            relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    if parts.len() < 2 {
        return manifest
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
    }
    let tag = &parts[parts.len() - 1];
    let mut name: Vec<&str> = parts[1..parts.len() - 1]
        .iter()
        .map(String::as_str)
        .collect();
    if name.first() == Some(&"library") {
        name.remove(0);
    }
    if name.is_empty() {
        return format!("{}:{tag}", parts[1]);
    }
    format!("{}:{tag}", name.join("/"))
}

#[cfg(test)]
mod tests {
    //! Same inputs as Purge `AIModelStoreScanTests` / `AIModelScanTests` (purge-app@7ef6695).
    //! Differences on purpose: sizes are logical, not allocated; Ollama and Draw Things pairs are
    //! listed but not offered.
    use super::*;
    use tempfile::TempDir;

    fn file(root: &Path, relative: &str, bytes: usize) -> PathBuf {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, vec![1_u8; bytes]).unwrap();
        path
    }

    fn units(store: &Path, source: &'static str) -> Vec<ModelUnit> {
        model_units(store, source, &mut || false).unwrap()
    }

    fn names(models: &[ModelUnit]) -> Vec<String> {
        let mut names: Vec<_> = models.iter().map(|model| model.name.clone()).collect();
        names.sort();
        names
    }

    #[test]
    fn hub_model_counts_each_blob_once_and_skips_datasets() {
        let home = TempDir::new().unwrap();
        let hub = home.path().join(".cache/huggingface/hub");
        let repo = "models--mlx-community--gemma-4";
        file(&hub, &format!("{repo}/blobs/aaa"), 4096);
        file(&hub, &format!("{repo}/blobs/bbb"), 8192);
        let snapshots = hub.join(repo).join("snapshots");
        std::fs::create_dir_all(snapshots.join("111")).unwrap();
        std::fs::create_dir_all(snapshots.join("222")).unwrap();
        std::os::unix::fs::symlink("../../blobs/aaa", snapshots.join("111/model.safetensors"))
            .unwrap();
        std::os::unix::fs::symlink("../../blobs/aaa", snapshots.join("222/model.safetensors"))
            .unwrap();
        std::os::unix::fs::symlink("../../blobs/bbb", snapshots.join("222/config.json")).unwrap();
        file(&hub, &format!("{repo}/refs/main"), 3);
        file(&hub, "datasets--org--set/blobs/ccc", 4096);

        let models = units(&hub, "Hugging Face");
        assert_eq!(names(&models), ["mlx-community/gemma-4"]);
        assert_eq!(models[0].size, 4096 + 8192 + 3);
        assert_eq!(models[0].path, hub.join(repo));
        assert!(models[0].removable);
    }

    #[test]
    fn gpt4all_lists_its_weight_files_and_nothing_else() {
        let home = TempDir::new().unwrap();
        let root = home
            .path()
            .join("Library/Application Support/nomic.ai/GPT4All");
        file(&root, "Llama-3.2-1B-Instruct-Q4_0.gguf", 4096);
        file(&root, "gpt4all-remote.rmodel", 200);
        file(&root, "localdocs_v3.db", 4096);

        assert_eq!(
            names(&units(&root, "GPT4All")),
            ["Llama-3.2-1B-Instruct-Q4_0.gguf"]
        );
    }

    #[test]
    fn jan_models_are_the_folders_that_hold_weights_named_without_the_hub_host() {
        let home = TempDir::new().unwrap();
        let current = home
            .path()
            .join("Library/Application Support/Jan/data/models");
        file(
            &current,
            "huggingface.co/bartowski/gemma-4-GGUF/gemma-4.gguf",
            4096,
        );
        file(
            &current,
            "huggingface.co/bartowski/gemma-4-GGUF/model.json",
            50,
        );
        let old = home.path().join("jan/models");
        file(&old, "tinyllama/model.gguf", 4096);

        let mut models = units(&current, "Jan");
        models.extend(units(&old, "Jan"));
        assert_eq!(names(&models), ["bartowski/gemma-4-GGUF", "tinyllama"]);
        assert!(models
            .iter()
            .all(|model| model.removable && model.path.is_dir()));
    }

    #[test]
    fn a_model_of_core_ml_bundles_or_weight_subfolders_is_one_row() {
        let home = TempDir::new().unwrap();
        let store = home.path().join("Documents/huggingface/models");
        let whisper = "argmaxinc/whisperkit-coreml/openai_whisper-large-v3";
        file(
            &store,
            &format!("{whisper}/AudioEncoder.mlmodelc/weights/weight.bin"),
            4096,
        );
        file(
            &store,
            &format!("{whisper}/TextDecoder.mlmodelc/coremldata.bin"),
            4096,
        );
        file(&store, &format!("{whisper}/config.json"), 100);
        file(&store, "org/sd/model_index.json", 100);
        file(&store, "org/sd/unet/diffusion.safetensors", 4096);
        file(&store, "org/sd/text_encoder/model.safetensors", 4096);

        let models = units(&store, "Hugging Face");
        assert_eq!(names(&models), [whisper, "org/sd"]);
        let paths: Vec<_> = models.iter().map(|model| model.path.clone()).collect();
        assert!(!paths.contains(&store.join(format!("{whisper}/AudioEncoder.mlmodelc"))));
        assert!(!paths.contains(&store.join("org/sd/unet")));
    }

    #[test]
    fn a_draw_things_model_counts_its_tensordata_and_is_not_offered() {
        let home = TempDir::new().unwrap();
        let root = home
            .path()
            .join("Library/Containers/com.liuliu.draw-things/Data/Documents/Models");
        file(&root, "flux_1_schnell_q8p.ckpt", 4096);
        file(&root, "flux_1_schnell_q8p.ckpt-tensordata", 8192);

        let models = units(&root, "Draw Things");
        assert_eq!(names(&models), ["flux_1_schnell_q8p.ckpt"]);
        assert_eq!(models[0].size, 12288);
        assert!(
            !models[0].removable,
            "trashing the .ckpt alone would leave the big half behind"
        );
    }

    #[test]
    fn diffusionbee_downloads_are_models() {
        let home = TempDir::new().unwrap();
        let downloads = home.path().join(".diffusionbee/downloads");
        file(&downloads, "sd-v1-5/model.ckpt", 4096);

        assert_eq!(names(&units(&downloads, "DiffusionBee")), ["sd-v1-5"]);
    }

    #[test]
    fn a_link_in_a_store_is_never_a_model() {
        let home = TempDir::new().unwrap();
        let store = home.path().join(".lmstudio/models");
        let elsewhere = home.path().join("Projects/app");
        file(&elsewhere, "weights.safetensors", 4096);
        std::fs::create_dir_all(&store).unwrap();
        std::os::unix::fs::symlink(&elsewhere, store.join("linked")).unwrap();

        assert!(units(&store, "LM Studio").is_empty());
    }

    fn ollama_store(root: &Path, models: &[(&str, &[&str])]) -> PathBuf {
        let store = root.join(".ollama/models");
        for (model, digests) in models {
            let layers: Vec<_> = digests
                .iter()
                .map(|digest| serde_json::json!({ "digest": format!("sha256:{digest}") }))
                .collect();
            let manifest = serde_json::json!({ "layers": layers }).to_string();
            let path = store.join(format!(
                "manifests/registry.ollama.ai/library/{model}/latest"
            ));
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, manifest).unwrap();
            for digest in *digests {
                file(&store, &format!("blobs/sha256-{digest}"), 4096);
            }
        }
        store
    }

    #[test]
    fn an_ollama_model_is_named_the_way_the_user_pulled_it_and_not_offered() {
        let home = TempDir::new().unwrap();
        let store = ollama_store(home.path(), &[("gemma4", &["aaa"])]);

        let models = units(&store, "Ollama");
        assert_eq!(names(&models), ["gemma4:latest"]);
        assert!(
            !models[0].removable,
            "Ollama keeps its own list; removing it is `ollama rm`"
        );
    }

    #[test]
    fn an_ollama_blob_shared_with_another_model_is_not_counted() {
        let home = TempDir::new().unwrap();
        let store = ollama_store(
            home.path(),
            &[
                ("gemma4", &["shared", "onlya"]),
                ("llama3", &["shared", "onlyb"]),
            ],
        );

        let models = units(&store, "Ollama");
        assert_eq!(names(&models), ["gemma4:latest", "llama3:latest"]);
        assert!(models.iter().all(|model| model.size == 4096));
    }
}

use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use nitro_core::io::{
	files::create_leading_dirs_async, json_from_file, json_to_file, json_to_file_pretty,
};
use nitro_instance::template::{
	ComponentApplyMode, ComponentMergeMode, DiscoveredComponent, TemplateComponent,
};
use nitro_shared::{NitroIcon, SubstringExt, io::check_path};

use crate::template::builtin::structured::{
	apply_json_at_path, discover_structured_components, empty_json_for_path, grab_json, hash_json,
	parse_structured_path,
};

pub async fn apply(
	component: &TemplateComponent,
	src_dir: &Path,
	dest_dir: &Path,
	apply_mode: ComponentApplyMode,
) -> anyhow::Result<()> {
	let (location_parts, raw_json_path) = component.path_parts();
	let json_path = parse_structured_path(raw_json_path)?;
	let merge_mode = component
		.merge_mode
		.unwrap_or(ComponentMergeMode::MergeUnder);

	match apply_mode {
		ComponentApplyMode::Save => {
			let src = src_dir.join(location_parts);
			if src.is_dir() {
				bail!("Cannot save JSON component from directory: {:?}", src);
			}
			let src_data: serde_json::Value = json_from_file(&src)
				.with_context(|| format!("Failed to read JSON component from {:?}", src))?;
			let component_data = grab_json(&src_data, &json_path)
				.with_context(|| {
					format!(
						"JSON component path {:?} was not found in {:?}",
						raw_json_path, src
					)
				})?
				.clone();
			let hash = hash_json(&component_data);
			let mut component = component.clone();
			component.set_hash_hex(&hash);

			let bucket_path = json_bucket_path(&component, dest_dir)?;
			let _ = create_leading_dirs_async(&bucket_path).await;
			let mut bucket = read_json_bucket(&bucket_path)?;
			if let Some(existing) = bucket.get(&component.hash)
				&& existing != &component_data
			{
				bail!(
					"JSON component hash {} already has different data in {:?}",
					component.hash,
					bucket_path
				);
			}
			bucket.insert(component.hash.clone(), component_data);
			write_json_bucket(&bucket_path, bucket)?;
		}
		ComponentApplyMode::Restore => {
			let bucket_path = json_bucket_path(component, src_dir)?;
			let bucket = read_json_bucket(&bucket_path)?;
			let component_data = bucket.get(&component.hash).with_context(|| {
				format!(
					"JSON component hash {} was not found in {:?}",
					component.hash, bucket_path
				)
			})?;

			let dest = dest_dir.join(location_parts);
			if !check_path(&dest) {
				bail!("Destination path is invalid: {:?}", dest);
			}
			let _ = create_leading_dirs_async(&dest).await;
			let mut dest_data = if dest.exists() {
				json_from_file(&dest)
					.with_context(|| format!("Failed to read JSON component from {:?}", dest))?
			} else {
				empty_json_for_path(&json_path)
			};
			apply_json_at_path(component_data, &mut dest_data, &json_path, merge_mode)?;
			json_to_file_pretty(&dest, &dest_data)
				.with_context(|| format!("Failed to write JSON to {:?}", dest))?;
		}
		ComponentApplyMode::TransferStorage => {
			let src_bucket_path = json_bucket_path(component, src_dir)?;
			let src_bucket = read_json_bucket(&src_bucket_path)?;
			let component_data = src_bucket.get(&component.hash).with_context(|| {
				format!(
					"JSON component hash {} was not found in {:?}",
					component.hash, src_bucket_path
				)
			})?;

			let dest_bucket_path = json_bucket_path(component, dest_dir)?;
			if src_bucket_path == dest_bucket_path {
				return Ok(());
			}
			let _ = create_leading_dirs_async(&dest_bucket_path).await;
			let mut dest_bucket = read_json_bucket(&dest_bucket_path)?;
			dest_bucket.insert(component.hash.clone(), component_data.clone());
			write_json_bucket(&dest_bucket_path, dest_bucket)?;
		}
	}

	Ok(())
}

pub fn discover_components(path: &str, dir: &Path) -> anyhow::Result<Vec<DiscoveredComponent>> {
	let (location, raw_json_path) = path.split_once(':').unwrap_or((path, ""));
	let path = if location.is_empty() {
		dir.to_owned()
	} else {
		dir.join(location)
	};
	if !path.exists() {
		return Ok(Vec::new());
	}
	if path.is_file() {
		let data: serde_json::Value = json_from_file(&path)
			.with_context(|| format!("Failed to read JSON component from {:?}", path))?;
		let location = path
			.strip_prefix(dir)
			.unwrap_or_else(|_| Path::new(location))
			.to_string_lossy();
		return discover_structured_components(&data, &location, raw_json_path);
	}
	if !path.is_dir() || !raw_json_path.is_empty() {
		return Ok(Vec::new());
	}

	let mut out = Vec::new();
	for entry in path.read_dir()? {
		let Ok(entry) = entry else {
			continue;
		};
		let Ok(file_type) = entry.file_type() else {
			continue;
		};
		if !file_type.is_dir()
			&& !entry
				.path()
				.extension()
				.map(|x| x == "json")
				.unwrap_or(false)
		{
			continue;
		}
		let icon = if file_type.is_dir() {
			NitroIcon::Folder
		} else {
			NitroIcon::CurlyBraces
		};

		let path = entry.path();
		let name = path
			.file_name()
			.unwrap_or_default()
			.to_string_lossy()
			.to_string();
		let relative_path = path
			.strip_prefix(dir)
			.unwrap_or_else(|_| Path::new(&name))
			.to_string_lossy()
			.to_string();

		let preview = if file_type.is_file() {
			std::fs::read_to_string(path)
				.ok()
				.and_then(|x| x.substring_ellipsis(0..16).to_string().into())
		} else {
			None
		};

		out.push(DiscoveredComponent {
			path: relative_path,
			name: Some(name),
			icon: Some(icon),
			preview,
			has_children: true,
			is_usable: !file_type.is_dir(),
		});
	}

	out.sort_by_key(|x| (x.preview.is_some(), x.name.clone()));

	Ok(out)
}

fn json_bucket_path(component: &TemplateComponent, storage_dir: &Path) -> anyhow::Result<PathBuf> {
	let hash_prefix = component
		.hash
		.get(..2)
		.context("JSON component hash must contain at least two characters")?;
	Ok(component
		.storage_path(storage_dir)
		.join(format!("{hash_prefix}.json")))
}

fn read_json_bucket(path: &Path) -> anyhow::Result<serde_json::Map<String, serde_json::Value>> {
	if !path.exists() {
		return Ok(serde_json::Map::new());
	}

	let bucket: serde_json::Value = json_from_file(path)
		.with_context(|| format!("Failed to read JSON bucket from {:?}", path))?;
	bucket
		.as_object()
		.cloned()
		.with_context(|| format!("JSON bucket at {:?} must contain an object", path))
}

fn write_json_bucket(
	path: &Path,
	bucket: serde_json::Map<String, serde_json::Value>,
) -> anyhow::Result<()> {
	json_to_file(path, &serde_json::Value::Object(bucket))
		.with_context(|| format!("Failed to write JSON bucket to {:?}", path))
}

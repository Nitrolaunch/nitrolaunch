use std::path::Path;

use anyhow::{Context, bail};
use nitro_core::io::{files::create_leading_dirs_async, json_from_file, json_to_file_pretty};
use nitro_instance::template::{
	ComponentApplyMode, ComponentMergeMode, DiscoveredComponent, TemplateComponent,
};
use nitro_shared::{NitroIcon, SubstringExt, io::check_path};

use crate::template::builtin::structured::{
	apply_json_at_path, discover_structured_components, empty_json_for_path, grab_json,
	load_structured_data, parse_structured_path, store_structured_data, transfer_structured_data,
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
			let hash = store_structured_data(&component_data, dest_dir)?;
			let mut component = component.clone();
			component.set_hash_hex(&hash);
		}
		ComponentApplyMode::Restore => {
			let component_data = load_structured_data(&component.hash, src_dir)?;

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
			apply_json_at_path(&component_data, &mut dest_data, &json_path, merge_mode)?;
			json_to_file_pretty(&dest, &dest_data)
				.with_context(|| format!("Failed to write JSON to {:?}", dest))?;
		}
		ComponentApplyMode::TransferStorage => {
			transfer_structured_data(&component.hash, src_dir, dest_dir)?;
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

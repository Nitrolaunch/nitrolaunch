use std::path::Path;

use anyhow::{Context, bail};
use nitro_core::io::{files::create_leading_dirs_async, json_from_file, json_to_file_pretty};
use nitro_instance::template::{
	ComponentApplyMode, ComponentContents, ComponentEdit, ComponentEditMode, ComponentInfo,
	ComponentLocation, ComponentMergeMode, DiscoveredComponent, TemplateComponent,
	structured::structured_component_info,
};
use nitro_shared::{NitroIcon, SubstringExt, io::check_path};

use nitro_instance::template::structured::{
	apply_json_at_path, component_contents, discover_structured_components, empty_json_for_path,
	grab_json, load_structured_data, parse_structured_path, remove_json_at_path,
	remove_structured_data, remove_structured_data_at_path, store_structured_data,
	transfer_structured_data,
};

const SKIPPED_HASH: &str = "SKIPPED";

pub async fn apply(
	component: &TemplateComponent,
	src_dir: &Path,
	dest_dir: &Path,
	apply_mode: ComponentApplyMode,
) -> anyhow::Result<Option<TemplateComponent>> {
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
			Ok(Some(component))
		}
		ComponentApplyMode::Restore => {
			let component_data =
				load_structured_data(&component.hash, src_dir)?.context("Data does not exist")?;

			let dest = dest_dir.join(location_parts);
			if check_path(&dest) {
				bail!("Destination path is invalid: {:?}", dest);
			}
			let _ = create_leading_dirs_async(&dest).await;
			let dest_exists = dest.exists();
			let mut dest_data = if dest_exists {
				json_from_file(&dest)
					.with_context(|| format!("Failed to read JSON component from {:?}", dest))?
			} else {
				empty_json_for_path(&json_path)
			};
			let pretemplate_data = if dest_exists {
				grab_json(&dest_data, &json_path).cloned()
			} else {
				None
			};
			match merge_mode {
				ComponentMergeMode::Skip => match pretemplate_data.as_ref() {
					Some(_) => {
						return Ok(Some(TemplateComponent {
							hash: SKIPPED_HASH.to_string(),
							..component.clone()
						}));
					}
					None => {}
				},
				ComponentMergeMode::Replace
				| ComponentMergeMode::MergeUnder
				| ComponentMergeMode::MergeOver
				| ComponentMergeMode::Append
				| ComponentMergeMode::Prepend => {}
			}
			let apply_merge_mode = match merge_mode {
				ComponentMergeMode::Skip => ComponentMergeMode::Replace,
				mode => mode,
			};
			apply_json_at_path(
				&component_data,
				&mut dest_data,
				&json_path,
				apply_merge_mode,
			)?;
			let pretemplate_component = match pretemplate_data {
				Some(pretemplate_data) => {
					let hash = store_structured_data(&pretemplate_data, src_dir)?;
					let mut pretemplate_component = component.clone();
					pretemplate_component.set_hash_hex(&hash);
					Some(pretemplate_component)
				}
				None => None,
			};
			json_to_file_pretty(&dest, &dest_data)
				.with_context(|| format!("Failed to write JSON to {:?}", dest))?;
			Ok(pretemplate_component)
		}
		ComponentApplyMode::TransferStorage => {
			transfer_structured_data(&component.hash, src_dir, dest_dir)?;
			Ok(None)
		}
		ComponentApplyMode::TransferInstance => {
			let src = src_dir.join(location_parts);
			if check_path(&src) {
				bail!("Source path is invalid: {:?}", src);
			}
			if src.is_dir() {
				bail!("Cannot transfer JSON component from directory: {:?}", src);
			}
			let src_data: serde_json::Value = json_from_file(&src)
				.with_context(|| format!("Failed to read JSON component from {:?}", src))?;
			let component_data = grab_json(&src_data, &json_path).with_context(|| {
				format!(
					"JSON component path {:?} was not found in {:?}",
					raw_json_path, src
				)
			})?;

			let dest = dest_dir.join(location_parts);
			if check_path(&dest) {
				bail!("Destination path is invalid: {:?}", dest);
			}
			create_leading_dirs_async(&dest).await?;
			let dest_exists = dest.exists();
			let mut dest_data = if dest_exists {
				json_from_file(&dest)
					.with_context(|| format!("Failed to read JSON component from {:?}", dest))?
			} else {
				empty_json_for_path(&json_path)
			};
			if merge_mode == ComponentMergeMode::Skip
				&& dest_exists
				&& grab_json(&dest_data, &json_path).is_some()
			{
				return Ok(None);
			}
			let apply_merge_mode = match merge_mode {
				ComponentMergeMode::Skip => ComponentMergeMode::Replace,
				mode => mode,
			};
			apply_json_at_path(component_data, &mut dest_data, &json_path, apply_merge_mode)?;
			json_to_file_pretty(&dest, &dest_data)
				.with_context(|| format!("Failed to write JSON to {:?}", dest))?;
			Ok(None)
		}
	}
}

pub async fn remove(
	component: &TemplateComponent,
	pretemplate_component: Option<&TemplateComponent>,
	storage_dir: &Path,
	dest_dir: &Path,
	location: ComponentLocation,
) -> anyhow::Result<()> {
	if component.hash == SKIPPED_HASH
		|| pretemplate_component.is_some_and(|component| component.hash == SKIPPED_HASH)
	{
		return Ok(());
	}

	let dest = match location {
		ComponentLocation::Instance => dest_dir.join(component.path_parts().0),
		ComponentLocation::Storage => {
			bail!("Cannot remove a JSON component from shared storage")
		}
	};
	if check_path(&dest) {
		bail!("Destination path is invalid: {:?}", dest);
	}
	if !dest.exists() {
		return Ok(());
	}

	let (_, raw_json_path) = component.path_parts();
	let json_path = parse_structured_path(raw_json_path)?;
	let pretemplate_data = pretemplate_component
		.map(|component| {
			load_structured_data(&component.hash, storage_dir)?
				.context("Pretemplate data was not found")
		})
		.transpose()?;
	let merge_mode = component
		.merge_mode
		.unwrap_or(ComponentMergeMode::MergeUnder);
	let mut dest_data: serde_json::Value = json_from_file(&dest)
		.with_context(|| format!("Failed to read JSON component from {:?}", dest))?;
	let component_data = if !component.hash.is_empty() {
		load_structured_data(&component.hash, storage_dir)?.context("Data does not exist")?
	} else {
		grab_json(&dest_data, &json_path)
			.with_context(|| {
				format!(
					"JSON component path {:?} was not found in {:?}",
					raw_json_path, dest
				)
			})?
			.clone()
	};
	let changed = remove_structured_data_at_path(
		&component_data,
		pretemplate_data.as_ref(),
		&mut dest_data,
		&json_path,
		merge_mode,
	)?;
	if !changed {
		return Ok(());
	}
	if json_path.is_empty() && pretemplate_data.is_none() && dest_data.is_null() {
		tokio::fs::remove_file(&dest)
			.await
			.with_context(|| format!("Failed to remove JSON file at {:?}", dest))?;
	} else {
		json_to_file_pretty(&dest, &dest_data)
			.with_context(|| format!("Failed to write JSON to {:?}", dest))?;
	}
	Ok(())
}

pub fn inspect_component(
	component: &TemplateComponent,
	storage_dir: &Path,
) -> anyhow::Result<ComponentInfo> {
	let component_data =
		load_structured_data(&component.hash, storage_dir)?.context("Data does not exist")?;
	Ok(structured_component_info(
		component.path.clone(),
		component.name.clone(),
		&component_data,
	))
}

pub fn get_component_contents(
	component: &TemplateComponent,
	subpath: Option<&str>,
	location: ComponentLocation,
	src_dir: &Path,
) -> anyhow::Result<ComponentContents> {
	let (data, path) = match location {
		ComponentLocation::Storage => {
			let data =
				load_structured_data(&component.hash, src_dir)?.context("Data does not exist")?;
			let path = parse_structured_path(subpath.unwrap_or_default())?;
			(data, path)
		}
		ComponentLocation::Instance => {
			let (location, raw_json_path) = component.path_parts();
			let path = parse_structured_path(raw_json_path)?;
			let file = src_dir.join(location);
			if check_path(&file) {
				bail!("Component path is invalid: {:?}", file);
			}
			let data = json_from_file(&file)
				.with_context(|| format!("Failed to read JSON component from {:?}", file))?;
			(data, path)
		}
	};

	let selected = grab_json(&data, &path).context("Path did not exist")?;
	component_contents(selected, subpath.unwrap_or_default())
}

pub fn edit_component(
	component: &TemplateComponent,
	subpath: Option<&str>,
	location: ComponentLocation,
	src_dir: &Path,
	edit: ComponentEdit,
	is_still_used: bool,
) -> anyhow::Result<Option<TemplateComponent>> {
	let value = match edit {
		ComponentEdit::Control(value) => Some(value),
		ComponentEdit::Remove => None,
		ComponentEdit::Text(_) => bail!("JSON components can only be edited with control edits"),
	};

	match location {
		ComponentLocation::Storage => {
			let mut data =
				load_structured_data(&component.hash, src_dir)?.context("Data does not exist")?;
			let path = parse_structured_path(subpath.unwrap_or_default())?;
			if grab_json(&data, &path).is_none() {
				bail!(
					"JSON component subpath {:?} was not found in {:?}",
					subpath.unwrap_or_default(),
					component.path
				);
			}
			if let Some(value) = value {
				apply_json_at_path(&value, &mut data, &path, ComponentMergeMode::Replace)?;
			} else {
				remove_json_at_path(&mut data, &path);
			}
			let hash = store_structured_data(&data, src_dir)?;
			let mut updated = component.clone();
			updated.set_hash_hex(&hash);
			if !is_still_used && updated.hash != component.hash {
				remove_structured_data(&component.hash, src_dir)?;
			}
			Ok(Some(updated))
		}
		ComponentLocation::Instance => {
			if subpath.is_some_and(|subpath| !subpath.is_empty()) {
				bail!("Subpaths are only supported for stored JSON components");
			}
			let (location, raw_json_path) = component.path_parts();
			let path = parse_structured_path(raw_json_path)?;
			let file = src_dir.join(location);
			if check_path(&file) {
				bail!("Component path is invalid: {:?}", file);
			}
			let mut data: serde_json::Value = json_from_file(&file)
				.with_context(|| format!("Failed to read JSON component from {:?}", file))?;
			if grab_json(&data, &path).is_none() {
				bail!(
					"JSON component path {:?} was not found in {:?}",
					raw_json_path,
					file
				);
			}
			if let Some(value) = value {
				apply_json_at_path(&value, &mut data, &path, ComponentMergeMode::Replace)?;
				json_to_file_pretty(&file, &data)
					.with_context(|| format!("Failed to write JSON to {:?}", file))?;
			}
			Ok(None)
		}
	}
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
			info: ComponentInfo {
				path: relative_path,
				name: Some(name),
				description: None,
				icon: Some(icon),
				preview,
				edit_mode: Some(ComponentEditMode::Explore),
				side: None,
			},
			has_children: true,
			is_usable: !file_type.is_dir(),
		});
	}

	out.sort_by_key(|x| (x.info.preview.is_some(), x.info.name.clone()));

	Ok(out)
}

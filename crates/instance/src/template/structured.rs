use std::path::{Path, PathBuf};

use crate::template::{
	ComponentContents, ComponentEditMode, ComponentInfo, ComponentMergeMode, DiscoveredComponent,
};
use anyhow::{Context, bail};
use nitro_shared::control::ControlSchema;
use nitro_shared::io::{create_leading_dirs, json_from_file_slow, json_to_file_slow};
use nitro_shared::util::merge_json_objects;
use nitro_shared::{NitroIcon, SubstringExt};

/// Part of a JSON path
#[derive(Debug, PartialEq, Eq)]
pub enum PathPart {
	/// Object key
	Key(String),
	/// Array index
	Index(usize),
}

/// Parses slash-separated paths. `#N` explicitly addresses an array index;
/// ordinary segments, including numeric ones, address object keys. Prefix a
/// key with `##` to address an object key that begins with `#`.
pub fn parse_structured_path(path: &str) -> anyhow::Result<Vec<PathPart>> {
	if path.is_empty() {
		return Ok(Vec::new());
	}

	path.split('/')
		.map(|part| {
			if let Some(key) = part.strip_prefix("##") {
				Ok(PathPart::Key(format!("#{key}")))
			} else if let Some(index) = part.strip_prefix('#') {
				let index = index
					.parse()
					.with_context(|| format!("Invalid JSON array index path segment: {part}"))?;
				Ok(PathPart::Index(index))
			} else if part.is_empty() {
				bail!("JSON path segments cannot be empty")
			} else {
				Ok(PathPart::Key(part.to_string()))
			}
		})
		.collect()
}

/// Returns an empty JSON value appropriate for the given path
pub fn empty_json_for_path(path: &[PathPart]) -> serde_json::Value {
	match path.first() {
		Some(PathPart::Index(_)) => serde_json::Value::Array(Vec::new()),
		Some(PathPart::Key(_)) => serde_json::Value::Object(serde_json::Map::new()),
		None => serde_json::Value::Null,
	}
}

/// Applies JSON data at the given path in the destination using the given merge mode
pub fn apply_json_at_path(
	src_data: &serde_json::Value,
	dest_data: &mut serde_json::Value,
	json_path: &[PathPart],
	merge_mode: ComponentMergeMode,
) -> anyhow::Result<()> {
	let Some((next_part, remaining_parts)) = json_path.split_first() else {
		match merge_mode {
			ComponentMergeMode::Replace => *dest_data = src_data.clone(),
			ComponentMergeMode::MergeUnder => {
				if let (serde_json::Value::Object(src), serde_json::Value::Object(dest)) =
					(src_data, &*dest_data)
				{
					let mut merged = src.clone();
					merge_json_objects(&mut merged, dest.clone());
					*dest_data = serde_json::Value::Object(merged);
				} else if dest_data.is_null() {
					*dest_data = src_data.clone();
				}
			}
			ComponentMergeMode::MergeOver => {
				if let (serde_json::Value::Object(src), serde_json::Value::Object(dest)) =
					(src_data, &*dest_data)
				{
					let mut merged = dest.clone();
					merge_json_objects(&mut merged, src.clone());
					*dest_data = serde_json::Value::Object(merged);
				} else {
					*dest_data = src_data.clone();
				}
			}
			ComponentMergeMode::Skip | ComponentMergeMode::Append | ComponentMergeMode::Prepend => {
				bail!("JSON merge mode {:?} is not implemented", merge_mode)
			}
		}
		return Ok(());
	};

	match next_part {
		PathPart::Key(key) => {
			if dest_data.is_null() {
				*dest_data = serde_json::Value::Object(serde_json::Map::new());
			}
			let serde_json::Value::Object(dest_map) = dest_data else {
				bail!("Cannot traverse JSON object key {key:?} through a non-object value")
			};
			let entry = dest_map
				.entry(key.clone())
				.or_insert_with(|| empty_json_for_path(remaining_parts));
			apply_json_at_path(src_data, entry, remaining_parts, merge_mode)?;
		}
		PathPart::Index(index) => {
			if dest_data.is_null() {
				*dest_data = serde_json::Value::Array(Vec::new());
			}
			let serde_json::Value::Array(dest_array) = dest_data else {
				bail!("Cannot traverse JSON array index {index} through a non-array value")
			};
			if *index >= dest_array.len() {
				dest_array.resize_with(index + 1, || serde_json::Value::Null);
			}
			if dest_array[*index].is_null() {
				dest_array[*index] = empty_json_for_path(remaining_parts);
			}
			apply_json_at_path(
				src_data,
				&mut dest_array[*index],
				remaining_parts,
				merge_mode,
			)?;
		}
	}

	Ok(())
}

/// Reverts JSON data at the given path in the destination using the given pretemplate data
pub fn remove_structured_data_at_path(
	template_data: &serde_json::Value,
	pretemplate_data: Option<&serde_json::Value>,
	dest_data: &mut serde_json::Value,
	json_path: &[PathPart],
	merge_mode: ComponentMergeMode,
) -> anyhow::Result<bool> {
	match merge_mode {
		ComponentMergeMode::Replace | ComponentMergeMode::Skip => {
			if grab_json(dest_data, json_path) != Some(template_data) {
				return Ok(false);
			}
			if let Some(previous) = pretemplate_data {
				apply_json_at_path(previous, dest_data, json_path, ComponentMergeMode::Replace)?;
			} else {
				remove_json_at_path(dest_data, json_path);
			}
			Ok(true)
		}
		ComponentMergeMode::MergeUnder | ComponentMergeMode::MergeOver => {
			let mut applied_data = pretemplate_data.cloned().unwrap_or(serde_json::Value::Null);
			apply_json_at_path(template_data, &mut applied_data, &[], merge_mode)?;
			let result = match grab_json_mut(dest_data, json_path) {
				Some(current) => undo_json_merge(pretemplate_data, &applied_data, current),
				None => return Ok(false),
			};
			match result {
				UndoResult::Unchanged => Ok(false),
				UndoResult::Changed => Ok(true),
				UndoResult::Remove => {
					remove_json_at_path(dest_data, json_path);
					Ok(true)
				}
			}
		}
		ComponentMergeMode::Append | ComponentMergeMode::Prepend => {
			bail!("JSON merge mode {:?} is not implemented", merge_mode)
		}
	}
}

fn grab_json_mut<'a>(
	data: &'a mut serde_json::Value,
	path: &[PathPart],
) -> Option<&'a mut serde_json::Value> {
	let Some((part, remaining_parts)) = path.split_first() else {
		return Some(data);
	};
	match part {
		PathPart::Key(key) => match data {
			serde_json::Value::Object(map) => grab_json_mut(map.get_mut(key)?, remaining_parts),
			_ => None,
		},
		PathPart::Index(index) => match data {
			serde_json::Value::Array(array) => {
				grab_json_mut(array.get_mut(*index)?, remaining_parts)
			}
			_ => None,
		},
	}
}

/// Removes JSON data at the given path in the destination
pub fn remove_json_at_path(data: &mut serde_json::Value, path: &[PathPart]) {
	let Some((part, remaining_parts)) = path.split_first() else {
		*data = serde_json::Value::Null;
		return;
	};
	match part {
		PathPart::Key(key) => {
			let serde_json::Value::Object(map) = data else {
				return;
			};
			if remaining_parts.is_empty() {
				map.remove(key);
			} else if let Some(value) = map.get_mut(key) {
				remove_json_at_path(value, remaining_parts);
			}
		}
		PathPart::Index(index) => {
			let serde_json::Value::Array(array) = data else {
				return;
			};
			let Some(value) = array.get_mut(*index) else {
				return;
			};
			if remaining_parts.is_empty() {
				*value = serde_json::Value::Null;
			} else {
				remove_json_at_path(value, remaining_parts);
			}
		}
	}
}

enum UndoResult {
	Unchanged,
	Changed,
	Remove,
}

fn undo_json_merge(
	before: Option<&serde_json::Value>,
	applied: &serde_json::Value,
	current: &mut serde_json::Value,
) -> UndoResult {
	if before == Some(applied) {
		return UndoResult::Unchanged;
	}

	match (before, applied) {
		(before, serde_json::Value::Object(applied))
			if before.is_none_or(|value| value.is_object()) =>
		{
			let serde_json::Value::Object(current) = current else {
				return UndoResult::Unchanged;
			};
			let mut changed = false;
			for (key, applied_value) in applied {
				let before_value = before.and_then(|value| value.as_object()?.get(key));
				if before_value == Some(applied_value) {
					continue;
				}
				let result = match current.get_mut(key) {
					Some(current_value) => {
						undo_json_merge(before_value, applied_value, current_value)
					}
					None => UndoResult::Unchanged,
				};
				match result {
					UndoResult::Unchanged => {}
					UndoResult::Changed => changed = true,
					UndoResult::Remove => {
						current.remove(key);
						changed = true;
					}
				}
			}
			if before.is_none() && current.is_empty() {
				UndoResult::Remove
			} else if changed {
				UndoResult::Changed
			} else {
				UndoResult::Unchanged
			}
		}
		_ if current == applied => match before {
			Some(before) => {
				*current = before.clone();
				UndoResult::Changed
			}
			None => UndoResult::Remove,
		},
		_ => UndoResult::Unchanged,
	}
}

/// Stores structured JSON data in the storage directory, returning its blake3 hash
pub fn store_structured_data(
	data: &serde_json::Value,
	storage_dir: &Path,
) -> anyhow::Result<[u8; 32]> {
	let hash = hash_json(data);
	let hash_hex = hex::encode(&hash);
	store_structured_data_with_hash(data, &hash_hex, storage_dir)?;
	Ok(hash)
}

/// Stores structured JSON data in the storage directory with the given blake3 hash
pub fn store_structured_data_with_hash(
	data: &serde_json::Value,
	hash: &str,
	storage_dir: &Path,
) -> anyhow::Result<()> {
	let bucket_path = structured_bucket_path(hash, storage_dir)?;
	create_leading_dirs(&bucket_path)
		.with_context(|| format!("Failed to create directories for {:?}", bucket_path))?;
	let mut bucket = read_structured_bucket(&bucket_path)?;
	if let Some(existing) = bucket.get(hash)
		&& existing != data
	{
		bail!(
			"Structured data hash {} already has different data in {:?}",
			hash,
			bucket_path
		);
	}
	bucket.insert(hash.to_string(), data.clone());
	write_structured_bucket(&bucket_path, bucket)?;
	Ok(())
}

/// Loads structured JSON data from the storage directory by its blake3 hash
pub fn load_structured_data(
	hash: &str,
	storage_dir: &Path,
) -> anyhow::Result<Option<serde_json::Value>> {
	let bucket_path = structured_bucket_path(hash, storage_dir)?;
	if !bucket_path.exists() {
		return Ok(None);
	}
	let bucket = read_structured_bucket(&bucket_path)?;
	Ok(bucket.get(hash).cloned())
}

/// Removes structured JSON data from the storage directory by its blake3 hash
pub fn remove_structured_data(hash: &str, storage_dir: &Path) -> anyhow::Result<()> {
	let bucket_path = structured_bucket_path(hash, storage_dir)?;
	if !bucket_path.exists() {
		return Ok(());
	}
	let mut bucket = read_structured_bucket(&bucket_path)?;
	if bucket.remove(hash).is_none() {
		return Ok(());
	}
	if bucket.is_empty() {
		std::fs::remove_file(&bucket_path).with_context(|| {
			format!("Failed to remove empty structured bucket {:?}", bucket_path)
		})?;
	} else {
		write_structured_bucket(&bucket_path, bucket)?;
	}
	Ok(())
}

/// Transfers structured JSON data from one storage directory to another by its blake3 hash
pub fn transfer_structured_data(hash: &str, src_dir: &Path, dest_dir: &Path) -> anyhow::Result<()> {
	let src_bucket_path = structured_bucket_path(hash, src_dir)?;
	let src_bucket = read_structured_bucket(&src_bucket_path)?;
	let data = src_bucket.get(hash).with_context(|| {
		format!(
			"Structured data hash {} was not found in {:?}",
			hash, src_bucket_path
		)
	})?;

	let dest_bucket_path = structured_bucket_path(hash, dest_dir)?;
	if src_bucket_path == dest_bucket_path {
		return Ok(());
	}
	create_leading_dirs(&dest_bucket_path)
		.with_context(|| format!("Failed to create directories for {:?}", dest_bucket_path))?;
	let mut dest_bucket = read_structured_bucket(&dest_bucket_path)?;
	dest_bucket.insert(hash.to_string(), data.clone());
	write_structured_bucket(&dest_bucket_path, dest_bucket)
}

fn structured_bucket_path(hash: &str, storage_dir: &Path) -> anyhow::Result<PathBuf> {
	let hash_prefix = hash
		.get(..2)
		.context("Structured data hash must contain at least two characters")?;
	Ok(storage_dir
		.join("structured")
		.join(format!("{hash_prefix}.json")))
}

fn read_structured_bucket(
	path: &Path,
) -> anyhow::Result<serde_json::Map<String, serde_json::Value>> {
	if !path.exists() {
		return Ok(serde_json::Map::new());
	}

	let bucket: serde_json::Value = json_from_file_slow(path)
		.with_context(|| format!("Failed to read structured data bucket from {:?}", path))?;
	bucket.as_object().cloned().with_context(|| {
		format!(
			"Structured data bucket at {:?} must contain an object",
			path
		)
	})
}

fn write_structured_bucket(
	path: &Path,
	bucket: serde_json::Map<String, serde_json::Value>,
) -> anyhow::Result<()> {
	json_to_file_slow(path, &serde_json::Value::Object(bucket))
		.with_context(|| format!("Failed to write structured data bucket to {:?}", path))
}

/// Grabs the requested JSON subdata from a JSON value.
pub fn grab_json<'a>(
	data: &'a serde_json::Value,
	path: &[PathPart],
) -> Option<&'a serde_json::Value> {
	let mut current = data;
	for part in path {
		current = match (part, current) {
			(PathPart::Key(key), serde_json::Value::Object(map)) => map.get(key)?,
			(PathPart::Index(index), serde_json::Value::Array(array)) => array.get(*index)?,
			_ => return None,
		};
	}
	Some(current)
}

/// Finds JSON subvalues at the given path
pub fn discover_structured_components(
	data: &serde_json::Value,
	location: &str,
	json_path: &str,
) -> anyhow::Result<Vec<DiscoveredComponent>> {
	let parsed_path = parse_structured_path(json_path)?;
	let data = grab_json(data, &parsed_path).with_context(|| {
		format!("JSON component path {json_path:?} was not found in {location:?}")
	})?;

	let mut components = Vec::new();
	let mut add_component = |name: String, path_segment: String, value: &serde_json::Value| {
		let has_children = value.is_array() || value.is_object();
		let json_path = if json_path.is_empty() {
			path_segment
		} else {
			format!("{json_path}/{path_segment}")
		};
		components.push(DiscoveredComponent {
			info: structured_component_info(format!("{location}:{json_path}"), Some(name), value),
			has_children,
			is_usable: true,
		});
	};

	match data {
		serde_json::Value::Object(map) => {
			for (key, value) in map {
				if key.is_empty() || key.contains('/') {
					bail!(
						"Cannot discover JSON object key {key:?}: structured paths cannot represent empty keys or keys containing '/'"
					);
				}
				let path_segment = if key.starts_with('#') {
					format!("#{key}")
				} else {
					key.clone()
				};
				add_component(key.clone(), path_segment, value);
			}
		}
		serde_json::Value::Array(array) => {
			for (index, value) in array.iter().enumerate() {
				let name = format!("#{index}");
				add_component(name.clone(), name, value);
			}
		}
		_ => {}
	}

	components.sort_by_key(|component| (!component.has_children, component.info.name.clone()));
	Ok(components)
}

/// Gets component contents at the given subpath
pub fn component_contents(
	value: &serde_json::Value,
	subpath: &str,
) -> anyhow::Result<ComponentContents> {
	match value {
		serde_json::Value::Object(map) => {
			let mut components = Vec::with_capacity(map.len());
			for (key, value) in map {
				let path_segment = if key.starts_with('#') {
					format!("#{key}")
				} else {
					key.clone()
				};
				let path = join_structured_path(subpath, &path_segment);
				components.push(structured_component_info(path, Some(key.clone()), value));
			}
			Ok(ComponentContents::Explore(components))
		}
		serde_json::Value::Array(values) => Ok(ComponentContents::Explore(
			values
				.iter()
				.enumerate()
				.map(|(index, value)| {
					let segment = format!("#{index}");
					structured_component_info(
						join_structured_path(subpath, &segment),
						Some(segment),
						value,
					)
				})
				.collect(),
		)),
		serde_json::Value::Bool(_) => Ok(ComponentContents::Control {
			schema: ControlSchema::Boolean,
			value: value.clone(),
		}),
		serde_json::Value::String(_) => Ok(ComponentContents::Control {
			schema: ControlSchema::String { lowercase: false },
			value: value.clone(),
		}),
		serde_json::Value::Number(_) => Ok(ComponentContents::Control {
			schema: ControlSchema::Number {
				min: None,
				max: None,
				step: 1.0,
				slider: false,
			},
			value: value.clone(),
		}),
		serde_json::Value::Null => Ok(ComponentContents::Control {
			schema: ControlSchema::Json,
			value: value.clone(),
		}),
	}
}

fn join_structured_path(parent: &str, child: &str) -> String {
	if parent.is_empty() {
		child.to_string()
	} else {
		format!("{parent}/{child}")
	}
}

/// Creates ComponentInfo for a structured JSON value
pub fn structured_component_info(
	path: String,
	name: Option<String>,
	value: &serde_json::Value,
) -> ComponentInfo {
	let icon = match value {
		serde_json::Value::Object(_) => NitroIcon::CurlyBraces,
		serde_json::Value::Array(_) => NitroIcon::Menu,
		serde_json::Value::String(_) => NitroIcon::Text,
		serde_json::Value::Number(_) => NitroIcon::Hashtag,
		serde_json::Value::Bool(true) => NitroIcon::Check,
		serde_json::Value::Bool(false) => NitroIcon::Cross,
		serde_json::Value::Null => NitroIcon::QuestionMark,
	};

	ComponentInfo {
		path,
		name,
		description: None,
		icon: Some(icon),
		preview: Some(value.to_string().substring_ellipsis(0..16).to_string()),
		edit_mode: Some(ComponentEditMode::Control),
		side: None,
	}
}

/// Hashes structured JSON
pub fn hash_json(value: &serde_json::Value) -> [u8; 32] {
	let mut hasher = blake3::Hasher::new();
	hash_json_impl(value, &mut hasher);
	hasher.finalize().into()
}

fn hash_json_impl(value: &serde_json::Value, hasher: &mut blake3::Hasher) {
	match value {
		serde_json::Value::Null => {
			hasher.update(&[0]);
			hasher.update(b"null");
		}
		serde_json::Value::Bool(b) => {
			hasher.update(&[1]);
			hasher.update(if *b { b"true" } else { b"false" });
		}
		serde_json::Value::Number(n) => {
			hasher.update(&[2]);
			hasher.update(n.to_string().as_bytes());
		}
		serde_json::Value::String(s) => {
			hasher.update(&[3]);
			hasher.update(s.as_bytes());
		}
		serde_json::Value::Array(arr) => {
			hasher.update(&[4]);
			for item in arr {
				hash_json_impl(item, hasher);
			}
		}
		serde_json::Value::Object(map) => {
			hasher.update(&[5]);
			let mut keys: Vec<_> = map.keys().collect();
			keys.sort();
			for key in keys {
				hasher.update(key.as_bytes());
				hash_json_impl(&map[key], hasher);
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use serde_json::json;

	use super::{
		PathPart, apply_json_at_path, discover_structured_components, grab_json,
		parse_structured_path,
	};
	use crate::template::ComponentMergeMode;

	#[test]
	fn structured_path_parsing_distinguishes_keys_from_array_indices() {
		assert_eq!(
			parse_structured_path("foo/0/#2").unwrap(),
			vec![
				PathPart::Key("foo".into()),
				PathPart::Key("0".into()),
				PathPart::Index(2),
			]
		);
		assert_eq!(
			parse_structured_path("##hash").unwrap(),
			vec![PathPart::Key("#hash".into())]
		);
		assert!(parse_structured_path("foo/#bad").is_err());
		assert!(parse_structured_path("foo//bar").is_err());
		assert!(parse_structured_path("").unwrap().is_empty());
	}

	#[test]
	fn grab_json_walks_object_and_array_paths() {
		let data = json!({"foo": {"0": [{"bar": 7}]}});
		let path = parse_structured_path("foo/0/#0/bar").unwrap();
		assert_eq!(grab_json(&data, &path), Some(&json!(7)));
	}

	#[test]
	fn grab_json_returns_none_for_missing_or_wrong_type_paths() {
		let data = json!({"foo": [7]});
		assert_eq!(
			grab_json(&data, &parse_structured_path("missing").unwrap()),
			None
		);
		assert_eq!(
			grab_json(&data, &parse_structured_path("foo/#1").unwrap()),
			None
		);
		assert_eq!(
			grab_json(&data, &parse_structured_path("foo/bar").unwrap()),
			None
		);
	}

	#[test]
	fn structured_discovery_returns_usable_object_and_array_children() {
		let data = json!({"section": {"object": {"enabled": true}, "items": [1, 2]}});
		let components = discover_structured_components(&data, "settings.json", "section").unwrap();

		assert_eq!(
			components
				.iter()
				.map(|component| component.info.path.as_str())
				.collect::<Vec<_>>(),
			vec![
				"settings.json:section/items",
				"settings.json:section/object"
			]
		);
		assert!(components.iter().all(|component| component.is_usable));
		assert!(components.iter().all(|component| component.has_children));
	}

	#[test]
	fn structured_discovery_encodes_array_indices_and_hash_keys() {
		let data = json!({"#key": [true], "array": [false]});
		let hash_key_components =
			discover_structured_components(&data, "settings.json", "##key").unwrap();
		let array_components =
			discover_structured_components(&data, "settings.json", "array").unwrap();

		assert_eq!(hash_key_components[0].info.path, "settings.json:##key/#0");
		assert_eq!(array_components[0].info.path, "settings.json:array/#0");
		assert_eq!(array_components[0].info.name.as_deref(), Some("#0"));
	}

	#[test]
	fn apply_json_replace_replaces_only_the_selected_destination_value() {
		let src = json!({"from_src": true});
		let mut dest = json!({"keep": 1, "foo": {"bar": {"from_dest": true}}});
		let path = parse_structured_path("foo/bar").unwrap();
		apply_json_at_path(&src, &mut dest, &path, ComponentMergeMode::Replace).unwrap();
		assert_eq!(dest, json!({"keep": 1, "foo": {"bar": {"from_src": true}}}));
	}

	#[test]
	fn apply_json_merge_under_keeps_destination_values() {
		let src = json!({"shared": "src", "src_only": 1, "nested": {"src": true}});
		let mut dest =
			json!({"foo": {"bar": {"shared": "dest", "dest_only": 2, "nested": {"dest": true}}}});
		let path = parse_structured_path("foo/bar").unwrap();
		apply_json_at_path(&src, &mut dest, &path, ComponentMergeMode::MergeUnder).unwrap();
		assert_eq!(
			dest,
			json!({"foo": {"bar": {
				"shared": "dest", "src_only": 1, "dest_only": 2,
				"nested": {"src": true, "dest": true}
			}}})
		);
	}

	#[test]
	fn apply_json_merge_over_keeps_source_values() {
		let src = json!({"shared": "src", "src_only": 1, "nested": {"src": true}});
		let mut dest =
			json!({"foo": {"bar": {"shared": "dest", "dest_only": 2, "nested": {"dest": true}}}});
		let path = parse_structured_path("foo/bar").unwrap();
		apply_json_at_path(&src, &mut dest, &path, ComponentMergeMode::MergeOver).unwrap();
		assert_eq!(
			dest,
			json!({"foo": {"bar": {
				"shared": "src", "src_only": 1, "dest_only": 2,
				"nested": {"src": true, "dest": true}
			}}})
		);
	}

	#[test]
	fn apply_json_creates_missing_object_and_array_parents() {
		let mut dest = serde_json::Value::Null;
		let path = parse_structured_path("foo/#1/bar").unwrap();
		apply_json_at_path(&json!(7), &mut dest, &path, ComponentMergeMode::Replace).unwrap();
		assert_eq!(dest, json!({"foo": [null, {"bar": 7}]}));
	}

	#[test]
	fn future_merge_modes_return_an_error_without_mutating_the_leaf() {
		for mode in [
			ComponentMergeMode::Skip,
			ComponentMergeMode::Append,
			ComponentMergeMode::Prepend,
		] {
			let mut dest = json!({"keep": true});
			assert!(apply_json_at_path(&json!(1), &mut dest, &[], mode).is_err());
			assert_eq!(dest, json!({"keep": true}));
		}
	}
}

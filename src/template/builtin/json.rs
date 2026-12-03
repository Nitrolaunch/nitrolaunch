use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use nitro_core::io::{
	files::create_leading_dirs_async, json_from_file, json_to_file, json_to_file_pretty,
};
use nitro_instance::template::{ComponentApplyMode, ComponentMergeMode, TemplateComponent};
use nitro_shared::{io::check_path, util::merge_json_objects};

pub async fn apply_json(
	component: &TemplateComponent,
	src_dir: &Path,
	dest_dir: &Path,
	apply_mode: ComponentApplyMode,
) -> anyhow::Result<()> {
	let (location_parts, raw_json_path) = component.path_parts();
	let json_path = parse_json_path(raw_json_path)?;
	let merge_mode = component
		.merge_mode
		.unwrap_or(ComponentMergeMode::MergeUnder);

	match apply_mode {
		ComponentApplyMode::Save => {
			let src = src_dir.join(location_parts);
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

			let bucket_path = json_bucket_path(component, dest_dir)?;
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
			apply_json_data(component_data, &mut dest_data, &json_path, merge_mode)?;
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

fn apply_json_data(
	src_data: &serde_json::Value,
	dest_data: &mut serde_json::Value,
	json_path: &[JsonPathPart],
	merge_mode: ComponentMergeMode,
) -> anyhow::Result<()> {
	apply_json_at_path(src_data, dest_data, json_path, merge_mode)
}

#[derive(Debug, PartialEq, Eq)]
enum JsonPathPart {
	Key(String),
	Index(usize),
}

/// Parses slash-separated paths. `#N` explicitly addresses an array index;
/// ordinary segments, including numeric ones, address object keys. Prefix a
/// key with `##` to address an object key that begins with `#`.
fn parse_json_path(path: &str) -> anyhow::Result<Vec<JsonPathPart>> {
	if path.is_empty() {
		return Ok(Vec::new());
	}

	path.split('/')
		.map(|part| {
			if let Some(key) = part.strip_prefix("##") {
				Ok(JsonPathPart::Key(format!("#{key}")))
			} else if let Some(index) = part.strip_prefix('#') {
				let index = index
					.parse()
					.with_context(|| format!("Invalid JSON array index path segment: {part}"))?;
				Ok(JsonPathPart::Index(index))
			} else if part.is_empty() {
				bail!("JSON path segments cannot be empty")
			} else {
				Ok(JsonPathPart::Key(part.to_string()))
			}
		})
		.collect()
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

fn empty_json_for_path(path: &[JsonPathPart]) -> serde_json::Value {
	match path.first() {
		Some(JsonPathPart::Index(_)) => serde_json::Value::Array(Vec::new()),
		Some(JsonPathPart::Key(_)) => serde_json::Value::Object(serde_json::Map::new()),
		None => serde_json::Value::Null,
	}
}

fn apply_json_at_path(
	src_data: &serde_json::Value,
	dest_data: &mut serde_json::Value,
	json_path: &[JsonPathPart],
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
		JsonPathPart::Key(key) => {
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
		JsonPathPart::Index(index) => {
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

/// Grabs the requested JSON subdata from a JSON value.
fn grab_json<'a>(
	data: &'a serde_json::Value,
	path: &[JsonPathPart],
) -> Option<&'a serde_json::Value> {
	let mut current = data;
	for part in path {
		current = match (part, current) {
			(JsonPathPart::Key(key), serde_json::Value::Object(map)) => map.get(key)?,
			(JsonPathPart::Index(index), serde_json::Value::Array(array)) => array.get(*index)?,
			_ => return None,
		};
	}
	Some(current)
}

#[cfg(test)]
mod tests {
	use serde_json::json;

	use super::{JsonPathPart, apply_json_data, grab_json, parse_json_path};
	use nitro_instance::template::ComponentMergeMode;

	#[test]
	fn json_path_parsing_distinguishes_keys_from_array_indices() {
		assert_eq!(
			parse_json_path("foo/0/#2").unwrap(),
			vec![
				JsonPathPart::Key("foo".into()),
				JsonPathPart::Key("0".into()),
				JsonPathPart::Index(2),
			]
		);
		assert_eq!(
			parse_json_path("##hash").unwrap(),
			vec![JsonPathPart::Key("#hash".into())]
		);
		assert!(parse_json_path("foo/#bad").is_err());
		assert!(parse_json_path("foo//bar").is_err());
		assert!(parse_json_path("").unwrap().is_empty());
	}

	#[test]
	fn grab_json_walks_object_and_array_paths() {
		let data = json!({"foo": {"0": [{"bar": 7}]}});
		let path = parse_json_path("foo/0/#0/bar").unwrap();
		assert_eq!(grab_json(&data, &path), Some(&json!(7)));
	}

	#[test]
	fn grab_json_returns_none_for_missing_or_wrong_type_paths() {
		let data = json!({"foo": [7]});
		assert_eq!(grab_json(&data, &parse_json_path("missing").unwrap()), None);
		assert_eq!(grab_json(&data, &parse_json_path("foo/#1").unwrap()), None);
		assert_eq!(grab_json(&data, &parse_json_path("foo/bar").unwrap()), None);
	}

	#[test]
	fn apply_json_replace_replaces_only_the_selected_destination_value() {
		let src = json!({"from_src": true});
		let mut dest = json!({"keep": 1, "foo": {"bar": {"from_dest": true}}});
		let path = parse_json_path("foo/bar").unwrap();
		apply_json_data(&src, &mut dest, &path, ComponentMergeMode::Replace).unwrap();
		assert_eq!(dest, json!({"keep": 1, "foo": {"bar": {"from_src": true}}}));
	}

	#[test]
	fn apply_json_merge_under_keeps_destination_values() {
		let src = json!({"shared": "src", "src_only": 1, "nested": {"src": true}});
		let mut dest =
			json!({"foo": {"bar": {"shared": "dest", "dest_only": 2, "nested": {"dest": true}}}});
		let path = parse_json_path("foo/bar").unwrap();
		apply_json_data(&src, &mut dest, &path, ComponentMergeMode::MergeUnder).unwrap();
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
		let path = parse_json_path("foo/bar").unwrap();
		apply_json_data(&src, &mut dest, &path, ComponentMergeMode::MergeOver).unwrap();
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
		let path = parse_json_path("foo/#1/bar").unwrap();
		apply_json_data(&json!(7), &mut dest, &path, ComponentMergeMode::Replace).unwrap();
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
			assert!(apply_json_data(&json!(1), &mut dest, &[], mode).is_err());
			assert_eq!(dest, json!({"keep": true}));
		}
	}
}

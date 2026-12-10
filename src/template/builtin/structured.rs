use anyhow::{Context, bail};
use nitro_instance::template::ComponentMergeMode;
use nitro_shared::util::merge_json_objects;

#[derive(Debug, PartialEq, Eq)]
pub enum PathPart {
	Key(String),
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

pub fn empty_json_for_path(path: &[PathPart]) -> serde_json::Value {
	match path.first() {
		Some(PathPart::Index(_)) => serde_json::Value::Array(Vec::new()),
		Some(PathPart::Key(_)) => serde_json::Value::Object(serde_json::Map::new()),
		None => serde_json::Value::Null,
	}
}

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

pub fn hash_json(value: &serde_json::Value) -> [u8; 32] {
	let mut hasher = blake3::Hasher::new();
	hash_json_impl(value, &mut hasher);
	hasher.finalize().into()
}

fn hash_json_impl(value: &serde_json::Value, hasher: &mut blake3::Hasher) {
	match value {
		serde_json::Value::Null => {
			hasher.update(b"null");
		}
		serde_json::Value::Bool(b) => {
			hasher.update(if *b { b"true" } else { b"false" });
		}
		serde_json::Value::Number(n) => {
			hasher.update(n.to_string().as_bytes());
		}
		serde_json::Value::String(s) => {
			hasher.update(s.as_bytes());
		}
		serde_json::Value::Array(arr) => {
			for item in arr {
				hash_json_impl(item, hasher);
			}
		}
		serde_json::Value::Object(map) => {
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

	use super::{PathPart, apply_json_at_path, grab_json, parse_structured_path};
	use nitro_instance::template::ComponentMergeMode;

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

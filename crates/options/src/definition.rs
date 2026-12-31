use std::{collections::HashMap, sync::LazyLock};

use nitro_shared::{
	Side,
	control::{
		Control,
		ControlSchema::{self},
	},
	util::to_string_json,
	versions::{VersionInfo, VersionPattern},
};
use serde::Deserialize;
use serde_json::{Number, Value};

use crate::client::keybinds::Keybind;

static CLIENT_DEFINITIONS_JSON: &str = include_str!("client.json");
/// Definitions of all options for the client
pub static CLIENT_DEFINITIONS: LazyLock<Vec<OptionDefinition>> = LazyLock::new(|| {
	serde_json::from_str(CLIENT_DEFINITIONS_JSON).expect("Failed to parse client.json")
});
static SERVER_DEFINITIONS_JSON: &str = include_str!("server.json");
/// Definitions of all options for the server
pub static SERVER_DEFINITIONS: LazyLock<Vec<OptionDefinition>> = LazyLock::new(|| {
	serde_json::from_str(SERVER_DEFINITIONS_JSON).expect("Failed to parse server.json")
});

/// Gets the definition of an option by id
pub fn get_definition(
	definitions: &'static LazyLock<Vec<OptionDefinition>>,
	id: &str,
) -> Option<&'static OptionDefinition> {
	definitions.iter().find(|def| def.control.id == id)
}

/// Gets the definitions of all options for a given side
pub fn get_definitions(side: Side) -> &'static LazyLock<Vec<OptionDefinition>> {
	match side {
		Side::Client => &CLIENT_DEFINITIONS,
		Side::Server => &SERVER_DEFINITIONS,
	}
}

/// Gets all the options under a given section
pub fn get_section_definitions(
	definitions: &'static LazyLock<Vec<OptionDefinition>>,
	section: &str,
) -> Vec<&'static OptionDefinition> {
	definitions
		.iter()
		.filter(|def| def.control.section.as_deref() == Some(section))
		.collect()
}

/// Gets the keys that are not defined in the definitions
pub fn get_custom_keys(
	definitions: &'static LazyLock<Vec<OptionDefinition>>,
	version_info: &VersionInfo,
	keys: &HashMap<String, String>,
) -> HashMap<String, String> {
	let mut keys = keys.clone();
	for def in definitions.iter() {
		def.remove_from_keys(&mut keys, version_info);
	}
	keys
}

/// Definition of an option which can be used for display, validation, and reading/writing
#[derive(Deserialize)]
pub struct OptionDefinition {
	/// Control to represent this option, with display properties, schema, path, etc
	#[serde(flatten)]
	pub control: Control,
	/// Mappings for this option, which define how to read/write the option
	pub mappings: Vec<OptionMapping>,
}

impl OptionDefinition {
	/// Gets the mapping for this option that matches the given version info
	pub fn get_mapping_for_version(&self, version_info: &VersionInfo) -> Option<&OptionMapping> {
		self.mappings
			.iter()
			.find(|mapping| mapping.version.matches_info(version_info))
	}

	/// Reads the value from the file, using the first mapping that matches the version info
	pub fn read(&self, value: &str, side: Side, version_info: &VersionInfo) -> Value {
		if let Some(mapping) = self.get_mapping_for_version(version_info) {
			mapping
				.codec
				.read(value, &self.control.schema, side, version_info)
		} else {
			Value::Null
		}
	}

	/// Reads the value from the keys, using the first mapping that matches the version info
	pub fn read_from_keys(
		&self,
		keys: &HashMap<String, String>,
		side: Side,
		version_info: &VersionInfo,
	) -> Value {
		if let Some(mapping) = self.get_mapping_for_version(version_info) {
			if let Some(value) = keys.get(&mapping.key) {
				return mapping
					.codec
					.read(value, &self.control.schema, side, version_info);
			}
		}
		Value::Null
	}

	/// Writes the value to the file, using the first mapping that matches the version info
	pub fn write(&self, value: &Value, side: Side, version_info: &VersionInfo) -> Option<String> {
		if let Some(mapping) = self.get_mapping_for_version(version_info) {
			mapping
				.codec
				.write(value, &self.control.schema, side, version_info)
		} else {
			None
		}
	}

	/// Writes the value to the keys, using the first mapping that matches the version info
	pub fn write_to_keys(
		&self,
		value: &Value,
		keys: &mut HashMap<String, String>,
		side: Side,
		version_info: &VersionInfo,
	) {
		if let Some(mapping) = self.get_mapping_for_version(version_info) {
			if let Some(value) =
				mapping
					.codec
					.write(value, &self.control.schema, side, version_info)
			{
				keys.insert(mapping.key.clone(), value);
			}
		}
	}

	/// Removes the value from the keys, using the first mapping that matches the version info
	pub fn remove_from_keys(&self, keys: &mut HashMap<String, String>, version_info: &VersionInfo) {
		if let Some(mapping) = self.get_mapping_for_version(version_info) {
			keys.remove(&mapping.key);
		}
	}
}

/// Definition of a mapping for an option, which defines how to read/write the option
#[derive(Deserialize)]
pub struct OptionMapping {
	/// Key in the options.txt or server.properties file for this option
	pub key: String,
	/// Minecraft version pattern for which this mapping is valid
	#[serde(default)]
	pub version: VersionPattern,
	/// Defines how to map to/from the string value of the option
	#[serde(default)]
	pub codec: OptionCodec,
}

/// Definition of a codec for an option, which defines how to map to/from the string value of the option
#[derive(Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OptionCodec {
	/// Stringifies the value as-is. For choices, the value is the choice's id.
	/// For booleans, the value is "true" or "false". For integers, the value is the integer as a string
	#[default]
	Default,
	/// Converts a choice to a number index, and true/false to 1/0
	Number,
	/// Converts a number to a scaled number, applying an offset and then scale factor when writing,
	/// and the inverse when reading
	ScaledNumber {
		/// Offset to apply to the number when writing
		offset: f32,
		/// Scale factor to apply to the number when writing
		scale: f32,
	},
	/// Writes values as the specified strings
	/// (an inverse map since json can't represent maps with non-string keys)
	Mapping(serde_json::Map<String, Value>),
	/// Like default, but won't write strings with quotes
	RawString,
}

impl OptionCodec {
	/// Reads the value from the file
	pub fn read(
		&self,
		value: &str,
		schema: &ControlSchema,
		side: Side,
		version_info: &VersionInfo,
	) -> Value {
		if let Self::Mapping(map) = self {
			if let Some(mapped_value) = map.get(value) {
				return mapped_value.clone();
			}
		}

		match schema {
			ControlSchema::Boolean => match self {
				Self::Number => Value::Bool(value == "1"),
				_ => Value::Bool(value == "true"),
			},
			ControlSchema::String { .. } => match (side, self) {
				(Side::Server, _) | (_, Self::RawString) => Value::String(value.to_string()),
				_ => Value::String(value.trim_matches('"').to_string()),
			},
			ControlSchema::Number { step, .. } => {
				let value = value.parse::<f64>().ok();
				value
					.map(|mut x| {
						if let Self::ScaledNumber { offset, scale } = self {
							x = (x - *offset as f64) / *scale as f64;
						}

						if *step == 1.0 {
							Value::Number(Number::from_i128(x as i128).unwrap())
						} else {
							Value::Number(Number::from_f64(x).unwrap())
						}
					})
					.unwrap_or(Value::Null)
			}
			ControlSchema::Choice { variants, .. } => match self {
				Self::Number => {
					if let Ok(index) = value.parse::<usize>() {
						if index < variants.len() {
							Value::String(
								variants[index]
									.id
									.as_deref()
									.unwrap_or_default()
									.to_string(),
							)
						} else {
							Value::Null
						}
					} else {
						Value::Null
					}
				}
				_ => {
					if variants.iter().any(|v| v.id.as_deref() == Some(value)) {
						Value::String(value.to_string())
					} else {
						Value::Null
					}
				}
			},
			ControlSchema::Keybind => {
				let before_1_13 = VersionPattern::Before("1.13".into()).matches_info(version_info);
				Keybind::read_keycode(value, before_1_13)
					.map(|k| Value::String(to_string_json(&k)))
					.unwrap_or(Value::Null)
			}
			ControlSchema::StringList => match side {
				Side::Server => Value::Array(
					value
						.split(',')
						.filter(|s| !s.is_empty())
						.map(|s| Value::String(s.replace("\\:", ":")))
						.collect(),
				),
				Side::Client => serde_json::from_str(value).unwrap_or(Value::Null),
			},
			ControlSchema::Json => serde_json::from_str(value).unwrap_or(Value::Null),
			_ => Value::Null,
		}
	}

	/// Writes the value to the file
	pub fn write(
		&self,
		value: &Value,
		schema: &ControlSchema,
		side: Side,
		version_info: &VersionInfo,
	) -> Option<String> {
		if let Self::Mapping(map) = self {
			if let Some(mapped_value) = map
				.iter()
				.find_map(|(k, v)| if v == value { Some(k.clone()) } else { None })
			{
				return Some(mapped_value);
			}
		}

		match schema {
			ControlSchema::Boolean => match self {
				Self::Number => Some(if value.as_bool()? { "1" } else { "0" }.to_string()),
				_ => Some(if value.as_bool()? { "true" } else { "false" }.to_string()),
			},
			ControlSchema::String { .. } => match (side, self) {
				(Side::Server, _) | (_, Self::RawString) => Some(value.as_str()?.to_string()),
				(Side::Client, _) => Some(format!("\"{}\"", value.as_str()?)),
			},
			ControlSchema::Number { step, .. } => {
				let mut x = value.as_f64()?;
				if let Self::ScaledNumber { offset, scale } = self {
					x = x * *scale as f64 + *offset as f64;
				}

				if *step == 1.0 {
					Some((x as i128).to_string())
				} else {
					Some(x.to_string())
				}
			}
			ControlSchema::Choice { variants, .. } => match self {
				Self::Number => {
					let id = value.as_str()?;
					let index = variants.iter().position(|v| v.id.as_deref() == Some(id))?;
					Some(index.to_string())
				}
				_ => Some(value.as_str()?.to_string()),
			},
			ControlSchema::Keybind => {
				let before_1_13 = VersionPattern::Before("1.13".into()).matches_info(version_info);
				let keybind = serde_json::from_value::<Keybind>(value.clone()).ok()?;
				Some(keybind.get_keycode(before_1_13))
			}
			ControlSchema::StringList => {
				let list = value.as_array()?;
				let list = list.iter().map(Value::as_str).collect::<Option<Vec<_>>>()?;
				match side {
					Side::Client => serde_json::to_string(&list).ok(),
					Side::Server => Some(list.join(",")),
				}
			}
			ControlSchema::Json => serde_json::to_string(value).ok(),
			_ => None,
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn test_definitions_load() {
		assert!(!CLIENT_DEFINITIONS.is_empty());
		assert!(!SERVER_DEFINITIONS.is_empty());
	}

	#[test]
	fn test_string_list_formats_by_side() {
		let schema = ControlSchema::StringList;
		let version_info = VersionInfo {
			version: "1.21".to_string(),
			versions: vec!["1.21".to_string()],
		};
		let values = serde_json::json!(["v1", "v2"]);

		assert_eq!(
			OptionCodec::Default.write(&values, &schema, Side::Client, &version_info),
			Some(r#"["v1","v2"]"#.to_string())
		);
		assert_eq!(
			OptionCodec::Default.write(&values, &schema, Side::Server, &version_info),
			Some("v1,v2".to_string())
		);
		assert_eq!(
			OptionCodec::Default.read(
				r#"["minecraft:vanilla","v2"]"#,
				&schema,
				Side::Client,
				&version_info
			),
			serde_json::json!(["minecraft:vanilla", "v2"])
		);
		assert_eq!(
			OptionCodec::Default.read(
				r#"minecraft\:vanilla,v2"#,
				&schema,
				Side::Server,
				&version_info
			),
			serde_json::json!(["minecraft:vanilla", "v2"])
		);
		assert_eq!(
			OptionCodec::Default.read("", &schema, Side::Server, &version_info),
			serde_json::json!([])
		);
	}
}

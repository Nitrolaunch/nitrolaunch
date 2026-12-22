use std::{collections::HashMap, sync::Arc};

use nitro_shared::{NitroIcon, Side};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A serializable value with a schema
#[derive(Serialize, Deserialize, Clone, PartialEq, Default)]
pub struct Control {
	/// Serialized field ID of this control. Can have dots to specify nested structure.
	pub id: String,
	/// Display name for this control
	pub name: String,
	/// Schema for this control
	pub schema: ControlSchema,
	/// Optional default value for this control
	#[serde(default)]
	pub default: Option<Value>,
	/// Tooltip / description for this control
	#[serde(default)]
	pub description: Option<String>,
	/// CSS color for the control. May not be used.
	#[serde(default)]
	pub color: Option<String>,
	/// Icon for the control. May not be used.
	#[serde(default)]
	pub icon: Option<NitroIcon>,
	/// Name of the section this control is in
	#[serde(default)]
	pub section: Option<String>,
	/// Whether to always serialize this control, even if it is the default value
	#[serde(default)]
	pub always_serialize: bool,
	/// Optional required side to show this control
	#[serde(default)]
	pub side: Option<Side>,
}

impl Control {
	/// Checks whether this control is visible in the control list given information
	pub fn is_visible(&self, side: Option<Side>) -> bool {
		if let ControlSchema::Section = &self.schema {
			return false;
		}
		if let Some(checked_side) = &self.side {
			side == Some(*checked_side)
		} else {
			true
		}
	}
}

/// Schema of possible values and the interface for a controllable value, like a config field
#[derive(Serialize, Deserialize, Clone, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
#[serde(tag = "type")]
pub enum ControlSchema {
	/// True / False
	#[default]
	Boolean,
	/// Define metadata for a section
	Section,
	/// Enumeration / Multiple choice
	Choice {
		/// The available variants
		variants: Vec<Variant>,
		/// Whether to use a dropdown
		#[serde(default)]
		dropdown: bool,
		/// Whether selection of multiple variants is allowed
		#[serde(default)]
		multiple: bool,
	},
	/// String of characters
	String {
		/// Whether to force the string to be lowercase
		#[serde(default)]
		lowercase: bool,
	},
	/// Absolute filesystem path
	Path {
		/// Whether to allow selection of directories
		#[serde(default)]
		directory: bool,
	},
	/// Number
	Number {
		/// Minimum value
		min: Option<f32>,
		/// Maximum value
		max: Option<f32>,
		/// Step value. If 1, number will be serialized as an integer.
		step: f32,
		/// Whether to use a slider for the value
		#[serde(default)]
		slider: bool,
	},
	/// List of simple string values
	StringList,
	// /// Optional guard around another control
	// Optional(Box<ControlSchema>),
	/// List of sub-objects
	List {
		/// Controls for each sub-object
		fields: Vec<Control>,
		/// Whether this is a schema of a list or string key-value map
		#[serde(default)]
		is_map: bool,
	},
	/// A raw JSON object
	Json,
	/// A keyboard keybind, following the schema of the nitro_options crate
	Keybind,
	/// A button that copies text
	CopyButton {
		/// Text to copy
		text: String,
	},
}

/// Variant of a choice control
#[derive(Serialize, Deserialize, Clone, PartialEq)]

pub struct Variant {
	/// ID of the variant. Can be null to specify a null variant.
	pub id: Option<String>,
	/// Display name of the variant
	pub name: String,
	/// Description of the variant
	#[serde(default)]
	pub description: Option<String>,
	/// Color of the variant
	#[serde(default)]
	pub color: Option<String>,
}

/// Configuration that is managed by controls
#[derive(Default, Clone, Debug)]
pub struct ControlledConfig {
	data: serde_json::Map<String, Value>,
}

impl ControlledConfig {
	/// Creates a new ControlledConfig with the given data
	pub fn new(data: serde_json::Map<String, Value>) -> Self {
		Self { data }
	}

	/// Updates the data of this ControlledConfig
	pub fn update(&mut self, new_data: serde_json::Map<String, Value>) {
		self.data = new_data;
	}

	/// Gets the data
	pub fn data(&self) -> &serde_json::Map<String, Value> {
		&self.data
	}

	/// Consumes the ControlledConfig and returns the data
	pub fn into_data(self) -> serde_json::Map<String, Value> {
		self.data
	}

	/// Gets the value of a key in the controlled config, using dot notation for nested keys
	pub fn get(&self, key: &str) -> Option<&Value> {
		let components = key.split('.').collect::<Vec<_>>();
		let mut current = &self.data;
		for component in components.iter().take(components.len() - 1) {
			if let Some(Value::Object(map)) = current.get(*component) {
				current = map;
			} else {
				return None;
			}
		}
		current.get(*components.last().unwrap())
	}

	/// Sets the value of a key in the controlled config, using dot notation for nested keys
	pub fn set(&mut self, key: &str, value: Value) {
		let components = key.split('.').collect::<Vec<_>>();
		let mut current = &mut self.data;
		for component in components.iter().take(components.len() - 1) {
			if !current.contains_key(*component) {
				current.insert(
					(*component).to_string(),
					Value::Object(serde_json::Map::new()),
				);
			}
			current = current
				.get_mut(*component)
				.unwrap()
				.as_object_mut()
				.unwrap();
		}
		current.insert(components.last().unwrap().to_string(), value);
	}

	/// Optimizes the controlled config by removing null values and empty objects
	pub fn optimize(&mut self) {
		let mut value = Value::Object(self.data.clone());
		Self::optimize_value(&mut value);
		if let Value::Object(map) = value {
			self.data = map;
		}
	}

	fn optimize_value(value: &mut Value) {
		if let Value::Object(map) = value {
			map.retain(|_, v| {
				Self::optimize_value(v);
				!v.is_null() && !(v.is_object() && v.as_object().unwrap().is_empty())
			});
		}
	}
}

/// Data for a section of controls, which can be used to group controls together in the UI
#[derive(Clone)]
pub struct ControlSection {
	/// ID of the section
	pub id: String,
	/// Display name of the section
	pub name: String,
	/// Icon for the section
	pub icon: NitroIcon,
	/// Controls in the section
	pub controls: Arc<[Control]>,
}

impl Default for ControlSection {
	fn default() -> Self {
		Self {
			id: String::new(),
			name: String::new(),
			icon: NitroIcon::Box,
			controls: Arc::default(),
		}
	}
}

impl ControlSection {
	/// Groups controls into sections based on their section field, and returns a map of section IDs to ControlSections
	pub fn sectionize(
		controls: &[Control],
		default_section: ControlSection,
	) -> HashMap<String, ControlSection> {
		let mut sections: HashMap<String, ControlSection> = HashMap::new();

		for control in controls {
			if let ControlSchema::Section = &control.schema {
				let section_id = control.id.clone();
				let section_name = control.name.clone();
				let section_icon = control.icon.clone().unwrap_or(default_section.icon);
				let section = sections.entry(section_id.clone()).or_default();
				section.id = section_id;
				section.name = section_name;
				section.icon = section_icon;
			} else {
				let section = if let Some(section_id) = &control.section {
					sections
						.entry(section_id.clone())
						.or_insert_with(|| ControlSection {
							id: section_id.clone(),
							name: section_id.clone(),
							..Default::default()
						})
				} else {
					sections
						.entry(default_section.id.clone())
						.or_insert_with(|| default_section.clone())
				};
				section.controls = section
					.controls
					.iter()
					.cloned()
					.chain(std::iter::once(control.clone()))
					.collect();
			}
		}

		sections
	}
}

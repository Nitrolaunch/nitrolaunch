use std::{
	collections::HashMap,
	hash::Hash,
	path::{Path, PathBuf},
	sync::LazyLock,
};

use nitro_config::template::TemplateConfig;
use nitro_shared::{NitroIcon, id::TemplateID};
use serde::{Deserialize, Serialize};

/// The name of the template data file inside a template
pub static TEMPLATE_DATA_JSON: &str = "template.json";

/// Built-in file component format
pub static BUILTIN_FILE_FORMAT: LazyLock<ComponentFormat> = LazyLock::new(|| ComponentFormat {
	id: "file".into(),
	name: "File".into(),
	plural_name: "Files".into(),
	icon: Some(NitroIcon::File),
	plugin: None,
	aliases: vec!["files".into()],
	merge_modes: {
		let mut map = HashMap::new();
		map.insert(ComponentMergeMode::Replace, "Files will replace existing files. Directories will be replaced including all of their contents.".into());
		map.insert(
			ComponentMergeMode::MergeUnder,
			"Existing files will be skipped. Existing directories will be merged with the new directory, preserving existing files and adding new ones.".into(),
		);
		map.insert(
			ComponentMergeMode::MergeOver,
			"Existing files will be replaced. Existing directories will be merged with the new directory, replacing existing files and adding new ones.".into(),
		);
		map.insert(
			ComponentMergeMode::Skip,
			"Existing files and directories will be skipped".into(),
		);
		map
	},
});

/// Built-in JSON component format
pub static BUILTIN_JSON_FORMAT: LazyLock<ComponentFormat> = LazyLock::new(|| ComponentFormat {
	id: "json".into(),
	name: "JSON".into(),
	plural_name: "JSON Data".into(),
	icon: Some(NitroIcon::CurlyBraces),
	plugin: None,
	aliases: Vec::new(),
	merge_modes: {
		let mut map = HashMap::new();
		map.insert(
			ComponentMergeMode::Replace,
			"The JSON data will replace existing data".into(),
		);
		map.insert(
			ComponentMergeMode::MergeUnder,
			"The JSON data will be merged with existing data, preserving existing keys and adding new ones".into(),
		);
		map.insert(
			ComponentMergeMode::MergeOver,
			"The JSON data will be merged with existing data, replacing existing keys and adding new ones. Arrays will overwrite.".into(),
		);
		map.insert(
			ComponentMergeMode::Skip,
			"Existing JSON data will be skipped".into(),
		);
		map
	},
});

/// Structure for the template.json file inside a template
#[derive(Serialize, Deserialize, Clone)]
pub struct TemplateData {
	/// Unique identifier for the template
	pub id: TemplateID,
	/// Configuration for instances using this template
	pub config: TemplateConfig,
	/// Registration for components in the template
	#[serde(default)]
	pub components: Vec<TemplateComponent>,
}

/// Registered component in a template
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct TemplateComponent {
	/// Path to the component, interpreted however the format of the component wants
	pub path: String,
	/// Format of the component
	pub format: String,
	/// The plugin where the format is from
	#[serde(default)]
	#[serde(skip_serializing_if = "Option::is_none")]
	pub plugin: Option<String>,
	/// Display name of the component
	#[serde(default)]
	#[serde(skip_serializing_if = "Option::is_none")]
	pub name: Option<String>,
	/// Merge mode for the component when applying it to a destination
	#[serde(default)]
	#[serde(skip_serializing_if = "Option::is_none")]
	pub merge_mode: Option<ComponentMergeMode>,
	/// Hash of the component. Can be whatever the format wants, but must be unique to the data of the component.
	pub hash: String,
}

impl TemplateComponent {
	/// Checks if this component is a built-in component, meaning it is not from a plugin
	pub fn is_builtin(&self) -> bool {
		self.plugin.is_none()
	}

	/// Sets the hash of the component to a hex-encoded string of the given hash
	pub fn set_hash_hex(&mut self, hash: &[u8]) {
		self.hash = hex::encode(hash);
	}

	/// Gets the hash of the component as a byte array if it is stored as hex
	pub fn get_hash_hex(&self) -> Vec<u8> {
		hex::decode(&self.hash).unwrap_or_default()
	}

	/// Gets the full path of the component, including the plugin and format
	pub fn full_path(&self) -> String {
		if let Some(plugin) = &self.plugin {
			format!("{plugin}/{}/{}", self.format, self.path)
		} else {
			format!("builtin/{}/{}", self.format, self.path)
		}
	}

	/// Splits the path of the component into location and file parts, before and after the first colon
	pub fn path_parts(&self) -> (&str, &str) {
		path_parts(&self.path)
	}

	/// Counts the number of components in the path, separated by slashes or colons
	pub fn path_len(&self) -> usize {
		path_len(&self.path)
	}

	/// Checks if this component is fully equal to another component, including the hash
	pub fn fully_equal(&self, other: &Self) -> bool {
		self == other && self.hash == other.hash && self.merge_mode == other.merge_mode
	}

	/// Gets the directory to store this component in the blob storage directory
	pub fn storage_path(&self, storage_dir: &Path) -> PathBuf {
		get_component_storage_path(&self.format, self.plugin.as_deref(), storage_dir)
	}
}

impl PartialEq for TemplateComponent {
	fn eq(&self, other: &Self) -> bool {
		self.path == other.path && self.format == other.format && self.plugin == other.plugin
	}
}

impl Eq for TemplateComponent {}

impl Hash for TemplateComponent {
	fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
		self.path.hash(state);
		self.format.hash(state);
		self.plugin.hash(state);
		self.hash.hash(state);
	}
}

/// Component that was found in an instance or storage. Represents a preview of the component.
#[derive(Serialize, Deserialize, Clone)]
pub struct DiscoveredComponent {
	/// Information about the component that was discovered
	pub info: ComponentInfo,
	/// Whether this component has subcomponents
	pub has_children: bool,
	/// Whether this component can be included or is just a branch for discovery
	pub is_usable: bool,
}

impl DiscoveredComponent {
	/// Creates a new DiscoveredComponent with the given path
	pub fn new(path: String) -> Self {
		Self {
			info: ComponentInfo::new(path),
			has_children: false,
			is_usable: true,
		}
	}

	/// Converts this DiscoveredComponent into a TemplateComponent with the given format, plugin, and hash
	pub fn to_template_component(
		&self,
		format: String,
		plugin: Option<String>,
		hash: String,
	) -> TemplateComponent {
		TemplateComponent {
			path: self.info.path.clone(),
			format,
			plugin,
			name: self.info.name.clone(),
			merge_mode: None,
			hash,
		}
	}

	/// Splits the path of the component into location and file parts, before and after the first colon
	pub fn path_parts(&self) -> (&str, &str) {
		path_parts(&self.info.path)
	}

	/// Counts the number of components in the path, separated by slashes or colons
	pub fn path_len(&self) -> usize {
		path_len(&self.info.path)
	}
}

impl PartialEq for DiscoveredComponent {
	fn eq(&self, other: &Self) -> bool {
		self.info.path == other.info.path
	}
}

impl Eq for DiscoveredComponent {}

/// Represents information about a component, used for previews
#[derive(Serialize, Deserialize, Clone)]
pub struct ComponentInfo {
	/// Path to the component, interpreted however the format of the component wants
	pub path: String,
	/// Display name of the component
	#[serde(default)]
	#[serde(skip_serializing_if = "Option::is_none")]
	pub name: Option<String>,
	/// Standardized icon for this component
	#[serde(default)]
	#[serde(skip_serializing_if = "Option::is_none")]
	pub icon: Option<NitroIcon>,
	/// A short preview of the contents of the component, if applicable and easily describable.
	#[serde(default)]
	#[serde(skip_serializing_if = "Option::is_none")]
	pub preview: Option<String>,
	/// The mode to use when editing this component, if it is editable
	#[serde(default)]
	#[serde(skip_serializing_if = "Option::is_none")]
	pub edit_mode: Option<ComponentEditMode>,
}

impl ComponentInfo {
	/// Creates a new ComponentInfo with the given path
	pub fn new(path: String) -> Self {
		Self {
			path,
			name: None,
			icon: None,
			preview: None,
			edit_mode: None,
		}
	}
}

/// A format for a component
#[derive(Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct ComponentFormat {
	/// The format ID of the component format
	pub id: String,
	/// Display name of the component format
	pub name: String,
	/// Display name of the component format in plural form
	pub plural_name: String,
	/// Standardized icon for the format
	#[serde(default)]
	#[serde(skip_serializing_if = "Option::is_none")]
	pub icon: Option<NitroIcon>,
	/// The plugin where the format is from
	pub plugin: Option<String>,
	/// Aliases for the format ID, used to make typing easier for users
	pub aliases: Vec<String>,
	/// Merge modes supported by the format, with descriptions for what each mode does
	pub merge_modes: HashMap<ComponentMergeMode, String>,
}

/// Determines the direction of applying a component to a destination
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ComponentApplyMode {
	/// We are saving the component to storage from an instance.
	/// In this mode, component hashes will be empty and must be calculated by the format.
	Save,
	/// We are restoring the component from storage into an instance
	Restore,
	/// We are transferring the component from one blob storage to another
	TransferStorage,
}

impl ComponentApplyMode {
	/// Gets the source location of the component based on the apply mode
	pub fn source_location(&self) -> ComponentLocation {
		match self {
			Self::Save => ComponentLocation::Instance,
			Self::Restore | Self::TransferStorage => ComponentLocation::Storage,
		}
	}

	/// Gets the destination location of the component based on the apply mode
	pub fn destination_location(&self) -> ComponentLocation {
		match self {
			Self::Save | Self::TransferStorage => ComponentLocation::Storage,
			Self::Restore => ComponentLocation::Instance,
		}
	}
}

/// Determines the location of a component, either in the instance directory or in blob storage
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ComponentLocation {
	/// The component is located in the instance directory
	Instance,
	/// The component is located in blob storage
	Storage,
}

/// Merge mode for components when applying a component to a destination
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default, Debug, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ComponentMergeMode {
	/// Merge the component underneath existing destination components
	#[default]
	MergeUnder,
	/// Merge the component on top of existing destination components
	MergeOver,
	/// Replace the existing destination components with the new component
	Replace,
	/// Do not apply the component if there are existing destination components
	Skip,
	/// Append the component to the existing destination components
	Append,
	/// Prepend the component to the existing destination components
	Prepend,
}

/// Mode for editing a component
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ComponentEditMode {
	/// Edit the component with a control
	Control,
	/// Edit the component with a text editor
	Text,
	/// Edit the component by viewing subcomponents. Used when editing a template.
	Explore,
}

fn path_parts(path: &str) -> (&str, &str) {
	path.split_once(':').unwrap_or((path, ""))
}

/// Counts the number of components in a path, separated by slashes or colons
fn path_len(path: &str) -> usize {
	let mut count = 0;
	for c in path.chars() {
		if c == '/' || c == ':' {
			count += 1;
		}
	}
	count
}

/// Gets the storage directory for a component based on the format and plugin
pub fn get_component_storage_path(
	format: &str,
	plugin: Option<&str>,
	storage_dir: &Path,
) -> PathBuf {
	let plugin = plugin.unwrap_or("builtin");
	storage_dir.join(format!("{plugin}.{format}"))
}

use std::{
	borrow::Cow,
	collections::HashMap,
	hash::Hash,
	path::{Path, PathBuf},
	sync::LazyLock,
};

use anyhow::{Context, bail};
use nitro_config::template::TemplateConfig;
use nitro_shared::{NitroIcon, control::ControlSchema, id::TemplateID};
use serde::{Deserialize, Serialize};

/// The name of the template data file inside a template
pub static TEMPLATE_DATA_JSON: &str = "template.json";
/// Special hash used to refer to a pretemplate component that was not saved because it was skipped.
pub static SKIPPED_HASH: &str = "SKIPPED";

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

/// An edit made to a component, potentially at a subpath
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComponentEdit {
	/// The component at this subpath was edited with new control contents
	Control(serde_json::Value),
	/// The component at this subpath was edited with new text contents
	Text(String),
	/// The component had this subpath removed
	Remove,
}

/// The contents of a component
#[derive(Serialize, Deserialize)]
pub enum ComponentContents {
	/// Control-based contents
	Control {
		/// The schema for the control
		schema: ControlSchema,
		/// The value of the component
		value: serde_json::Value,
	},
	/// Text-editor contents
	Text(String),
	/// Exploration contents
	Explore(Vec<ComponentInfo>),
}

impl Default for ComponentContents {
	fn default() -> Self {
		Self::Control {
			schema: ControlSchema::default(),
			value: serde_json::Value::Null,
		}
	}
}

/// Helper trait for implementing a component format
#[async_trait::async_trait]
pub trait ComponentFormatImpl: Send + Sync {
	/// The type of data that this component format uses
	type Data: Send + Sync + Clone;
	/// The default merge mode for this component format
	const DEFAULT_MERGE_MODE: ComponentMergeMode;

	// Core methods, must be implemented

	/// Calculates a hash for the given component data
	async fn hash_data(&mut self, data: &Self::Data) -> String;

	/// Checks if the given path is valid for this component format
	fn check_path(&self, path: &str) -> anyhow::Result<()> {
		let _ = path;
		Ok(())
	}

	/// Reads component data from the given path in the instance directory
	async fn read_instance(
		&self,
		path: &str,
		instance_dir: &Path,
	) -> anyhow::Result<Option<Self::Data>>;

	/// Writes leaf component data to the given path in the instance directory.
	/// Acts like `replace` mode.
	async fn write_instance(
		&mut self,
		path: &str,
		data: &Self::Data,
		instance_dir: &Path,
	) -> anyhow::Result<()>;

	/// Reads component data from the given hash in blob storage
	async fn read_storage(
		&self,
		hash: &str,
		storage_dir: &Path,
	) -> anyhow::Result<Option<Self::Data>>;

	/// Writes component data to the given hash in blob storage
	async fn write_storage(
		&mut self,
		hash: &str,
		data: &Self::Data,
		storage_dir: &Path,
	) -> anyhow::Result<()>;

	/// Removes component data from the given path in the instance directory
	async fn remove_instance(
		&mut self,
		path: &str,
		hash: Option<&str>,
		merge_mode: ComponentMergeMode,
		pretemplate_component: Option<&TemplateComponent>,
		instance_dir: &Path,
	) -> anyhow::Result<()>;

	/// Removes component data from the given hash in blob storage
	async fn remove_storage(&mut self, hash: &str, storage_dir: &Path) -> anyhow::Result<()>;

	/// Removes component data from the given subpath in component data
	async fn remove_subpath(&mut self, data: &mut Self::Data, subpath: &str) -> anyhow::Result<()>;

	/// Converts control data to component contents
	fn to_contents(&self, data: &Self::Data, subpath: &str) -> anyhow::Result<ComponentContents>;

	/// Edits text at the given subpath in component data. Can be unsupported.
	async fn edit_subpath_text(
		&mut self,
		data: &mut Self::Data,
		subpath: &str,
		contents: String,
	) -> anyhow::Result<()>;

	/// Edits a control at the given subpath in component data. Can be unsupported.
	async fn edit_subpath_control(
		&mut self,
		data: &mut Self::Data,
		subpath: &str,
		contents: serde_json::Value,
	) -> anyhow::Result<()>;

	/// Explores subcomponents of a component at the given subcomponent path.
	/// `populate_contents` determines whether the data of leaf subcomponents should be populated or not.
	async fn explore<'c>(
		&self,
		subcomponent: &'c Subcomponent<'c, Self::Data>,
		populate_contents: bool,
	) -> anyhow::Result<Vec<Subcomponent<'c, Self::Data>>>;

	// Secondary methods that use primary ones

	/// Determines whether pretemplate data should be saved for an existing component.
	fn should_save_pretemplate(&self, _merge_mode: ComponentMergeMode, _data: &Self::Data) -> bool {
		true
	}

	/// Checks if a component exists in the instance directory at the given path
	async fn exists_in_instance(&self, path: &str, instance_dir: &Path) -> anyhow::Result<bool> {
		self.read_instance(path, instance_dir)
			.await
			.map(|res| res.is_some())
	}

	/// Checks if a component exists in blob storage at the given hash
	async fn exists_in_storage(&self, hash: &str, storage_dir: &Path) -> anyhow::Result<bool> {
		self.read_storage(hash, storage_dir)
			.await
			.map(|res| res.is_some())
	}

	/// Calculates a hash for the given path in an instance
	async fn hash_instance(&mut self, path: &str, instance_dir: &Path) -> anyhow::Result<String> {
		if let Some(data) = self.read_instance(path, instance_dir).await? {
			Ok(self.hash_data(&data).await)
		} else {
			bail!("Component data not found in instance for path: {}", path);
		}
	}

	/// Saves a component from the instance directory to blob storage.
	/// Returns the hash of the newly stored component.
	async fn save(
		&mut self,
		component: &TemplateComponent,
		instance_dir: &Path,
		storage_dir: &Path,
	) -> anyhow::Result<String> {
		self.check_path(&component.path)?;
		if let Some(data) = self.read_instance(&component.path, instance_dir).await? {
			let hash = self.hash_data(&data).await;
			self.write_storage(&hash, &data, storage_dir).await?;
			Ok(hash)
		} else {
			bail!(
				"Component data not found in instance for path: {}",
				component.path
			);
		}
	}

	/// Restores a component from blob storage to the instance directory.
	/// Does not save a pretemplate component.
	async fn restore(
		&mut self,
		component: &TemplateComponent,
		storage_dir: &Path,
		instance_dir: &Path,
	) -> anyhow::Result<()> {
		self.check_path(&component.path)?;
		if let Some(data) = self.read_storage(&component.hash, storage_dir).await? {
			let merge_mode = component.merge_mode.unwrap_or(Self::DEFAULT_MERGE_MODE);
			if let ComponentMergeMode::Skip = merge_mode {
				if self
					.exists_in_instance(&component.path, instance_dir)
					.await?
				{
					return Ok(());
				}
			}
			if let ComponentMergeMode::Replace = merge_mode {
				self.remove_instance(
					&component.path,
					None,
					merge_mode,
					Some(component),
					instance_dir,
				)
				.await?;
			}
			let mut subcomponent = Subcomponent {
				data: Some(Cow::Borrowed(&data)),
				component: DiscoveredComponent::new(component.path.clone()),
			};
			let has_children = self.explore(&subcomponent, false).await?.len() > 0;
			subcomponent.component.has_children = has_children;
			self.restore_recursive(component, &subcomponent, storage_dir, instance_dir)
				.await
		} else {
			bail!(
				"Component data not found in storage for hash: {}",
				component.hash
			);
		}
	}

	/// Restores a component from blob storage to the instance directory. Works recursively.
	/// `component` is always the root level stored component.
	async fn restore_recursive(
		&mut self,
		base_component: &TemplateComponent,
		subcomponent: &Subcomponent<'_, Self::Data>,
		storage_dir: &Path,
		instance_dir: &Path,
	) -> anyhow::Result<()> {
		self.check_path(&subcomponent.component.info.path)?;
		let merge_mode = base_component
			.merge_mode
			.unwrap_or(Self::DEFAULT_MERGE_MODE);
		// TODO: Handle append and prepend modes
		if subcomponent.component.has_children {
			let children = self.explore(subcomponent, true).await?;

			for child in children {
				self.restore_recursive(base_component, &child, storage_dir, instance_dir)
					.await?;
			}
			Ok(())
		} else if let Some(data) = &subcomponent.data {
			if let ComponentMergeMode::Skip | ComponentMergeMode::MergeUnder = merge_mode {
				if self
					.exists_in_instance(&subcomponent.component.info.path, instance_dir)
					.await?
				{
					return Ok(());
				}
			}
			self.write_instance(&subcomponent.component.info.path, data, instance_dir)
				.await?;
			Ok(())
		} else {
			bail!(
				"Component data not populated for path: {}",
				subcomponent.component.info.path
			);
		}
	}

	/// Transfers a component from one blob storage to another
	async fn transfer_storage(
		&mut self,
		component: &TemplateComponent,
		src_storage_dir: &Path,
		dest_storage_dir: &Path,
	) -> anyhow::Result<()> {
		if let Some(data) = self.read_storage(&component.hash, src_storage_dir).await? {
			self.write_storage(&component.hash, &data, dest_storage_dir)
				.await
		} else {
			bail!(
				"Component data not found in source storage for hash: {}",
				component.hash
			);
		}
	}

	/// Recursively reverts changes to a component back to the pre-template state
	async fn revert_recursive(
		&mut self,
		base_component: &TemplateComponent,
		subcomponent: &Subcomponent<'_, Self::Data>,
		pretemplate_component: Option<&TemplateComponent>,
		pretemplate_subcomponent: Option<&Subcomponent<'_, Self::Data>>,
		storage_dir: &Path,
		instance_dir: &Path,
	) -> anyhow::Result<()> {
		let merge_mode = base_component
			.merge_mode
			.unwrap_or(Self::DEFAULT_MERGE_MODE);
		let path = &subcomponent.component.info.path;
		self.check_path(path)?;

		match merge_mode {
			ComponentMergeMode::Replace => {
				let Some(current_data) = self.read_instance(path, instance_dir).await? else {
					return Ok(());
				};
				if self.hash_data(&current_data).await != base_component.hash {
					return Ok(());
				}
				if let Some(previous_subcomponent) =
					pretemplate_subcomponent.filter(|previous| previous.data.is_some())
				{
					let previous_component = pretemplate_component
						.context("Pretemplate component metadata is missing")?;
					self.remove_instance(
						path,
						Some(&base_component.hash),
						merge_mode,
						None,
						instance_dir,
					)
					.await?;
					return self
						.restore_recursive(
							previous_component,
							previous_subcomponent,
							storage_dir,
							instance_dir,
						)
						.await;
				}
				return self
					.remove_instance(
						path,
						Some(&base_component.hash),
						merge_mode,
						None,
						instance_dir,
					)
					.await;
			}
			ComponentMergeMode::Skip
			| ComponentMergeMode::MergeUnder
			| ComponentMergeMode::MergeOver => {}
			ComponentMergeMode::Append | ComponentMergeMode::Prepend => {
				bail!(
					"Unsupported merge mode for component removal: {:?}",
					merge_mode
				);
			}
		}

		if subcomponent.component.has_children {
			let children = self.explore(subcomponent, true).await?;
			if !children.is_empty() {
				let previous_children = match pretemplate_subcomponent {
					Some(previous) if previous.component.has_children => {
						self.explore(previous, true).await?
					}
					_ => Vec::new(),
				};
				for child in children {
					let previous = previous_children
						.iter()
						.find(|previous| previous.component.info.path == child.component.info.path);
					self.revert_recursive(
						base_component,
						&child,
						pretemplate_component,
						previous,
						storage_dir,
						instance_dir,
					)
					.await?;
				}
				return Ok(());
			}
		}

		let data = subcomponent
			.data
			.as_ref()
			.with_context(|| format!("Component data not populated for path: {path}"))?;
		if matches!(
			merge_mode,
			ComponentMergeMode::Skip | ComponentMergeMode::MergeUnder
		) && pretemplate_subcomponent.is_some()
		{
			return Ok(());
		}
		let template_hash = self.hash_data(data).await;
		let Some(current_data) = self.read_instance(path, instance_dir).await? else {
			return Ok(());
		};
		if self.hash_data(&current_data).await != template_hash {
			return Ok(());
		}
		if merge_mode == ComponentMergeMode::MergeOver {
			if let Some(previous) = pretemplate_subcomponent {
				let previous_data = previous
					.data
					.as_ref()
					.with_context(|| format!("Pretemplate data not populated for path: {path}"))?;
				return self.write_instance(path, previous_data, instance_dir).await;
			}
		}
		self.remove_instance(path, Some(&template_hash), merge_mode, None, instance_dir)
			.await
	}

	/// Applies an edit to a component in storage
	async fn edit_storage(
		&mut self,
		component: &TemplateComponent,
		subpath: &str,
		edit: ComponentEdit,
		storage_dir: &Path,
		is_still_used: bool,
	) -> anyhow::Result<Option<TemplateComponent>> {
		self.check_path(&component.path)?;
		if let Some(mut data) = self.read_storage(&component.hash, storage_dir).await? {
			match edit {
				ComponentEdit::Text(contents) => {
					self.edit_subpath_text(&mut data, subpath, contents).await?
				}
				ComponentEdit::Control(contents) => {
					self.edit_subpath_control(&mut data, subpath, contents)
						.await?
				}
				ComponentEdit::Remove => self.remove_subpath(&mut data, subpath).await?,
			}
			let new_hash = self.hash_data(&data).await;
			if new_hash == component.hash {
				return Ok(None);
			}
			self.write_storage(&new_hash, &data, storage_dir).await?;
			if !is_still_used {
				self.remove_storage(&component.hash, storage_dir).await?;
			}
			Ok(Some(TemplateComponent {
				hash: new_hash,
				..component.clone()
			}))
		} else {
			bail!(
				"Component data not found in storage for hash: {}",
				component.hash
			);
		}
	}

	/// Applies an edit to a component in an instance
	async fn edit_instance(
		&mut self,
		component: &TemplateComponent,
		subpath: &str,
		edit: ComponentEdit,
		instance_dir: &Path,
	) -> anyhow::Result<()> {
		self.check_path(&component.path)?;
		if let Some(mut data) = self.read_instance(&component.path, instance_dir).await? {
			match edit {
				ComponentEdit::Text(contents) => {
					self.edit_subpath_text(&mut data, subpath, contents).await?
				}
				ComponentEdit::Control(contents) => {
					self.edit_subpath_control(&mut data, subpath, contents)
						.await?
				}
				ComponentEdit::Remove => self.remove_subpath(&mut data, subpath).await?,
			}
			self.write_instance(&component.path, &data, instance_dir)
				.await
		} else {
			bail!(
				"Component data not found in instance for path: {}",
				component.path
			);
		}
	}

	/// Gets the contents of a component in an instance directory
	async fn get_contents_instance(
		&self,
		component: &TemplateComponent,
		instance_dir: &Path,
	) -> anyhow::Result<ComponentContents> {
		self.check_path(&component.path)?;
		let data = self
			.read_instance(&component.path, instance_dir)
			.await?
			.with_context(|| {
				format!(
					"Component data not found in storage for hash: {}",
					component.hash
				)
			})?;
		self.to_contents(&data, "")
	}

	/// Gets the contents of a component in blob storage at the given subpath
	async fn get_contents_storage(
		&self,
		component: &TemplateComponent,
		subpath: &str,
		storage_dir: &Path,
	) -> anyhow::Result<ComponentContents> {
		self.check_path(&component.path)?;
		let data = self
			.read_storage(&component.hash, storage_dir)
			.await?
			.with_context(|| {
				format!(
					"Component data not found in storage for hash: {}",
					component.hash
				)
			})?;
		self.to_contents(&data, subpath)
	}

	// Primary methods exposed to the template system

	/// Copies a component from a source to a destination.
	/// Returns the pretemplate component in Restore mode, and the new component in Save mode. Otherwise returns None.
	async fn apply(
		&mut self,
		component: &TemplateComponent,
		mode: ComponentApplyMode,
		src_dir: &Path,
		dest_dir: &Path,
	) -> anyhow::Result<Option<TemplateComponent>> {
		self.check_path(&component.path)?;
		match mode {
			ComponentApplyMode::Save => {
				let hash = self.save(component, src_dir, dest_dir).await?;
				Ok(Some(TemplateComponent {
					hash,
					..component.clone()
				}))
			}
			ComponentApplyMode::Restore => {
				let merge_mode = component.merge_mode.unwrap_or(Self::DEFAULT_MERGE_MODE);
				let existing_data = self.read_instance(&component.path, dest_dir).await?;
				let exists = existing_data.is_some();
				let skip_pretemplate = merge_mode == ComponentMergeMode::Skip
					|| (merge_mode == ComponentMergeMode::MergeUnder
						&& existing_data
							.as_ref()
							.is_some_and(|data| !self.should_save_pretemplate(merge_mode, data)));
				let pretemplate_hash = if skip_pretemplate && exists {
					Some(SKIPPED_HASH.to_string())
				} else if exists {
					Some(self.save(component, dest_dir, src_dir).await?)
				} else {
					None
				};
				let pretemplate_component = pretemplate_hash.map(|hash| TemplateComponent {
					hash,
					..component.clone()
				});

				self.restore(component, src_dir, dest_dir).await?;

				Ok(pretemplate_component)
			}
			ComponentApplyMode::TransferStorage => {
				self.transfer_storage(component, src_dir, dest_dir).await?;
				Ok(None)
			}
		}
	}

	/// Removes/reverts a component
	async fn remove(
		&mut self,
		component: &TemplateComponent,
		pretemplate_component: Option<&TemplateComponent>,
		location: ComponentLocation,
		storage_dir: &Path,
		dest_dir: &Path,
	) -> anyhow::Result<()> {
		self.check_path(&component.path)?;
		match location {
			ComponentLocation::Instance => {
				let merge_mode = component.merge_mode.unwrap_or(Self::DEFAULT_MERGE_MODE);
				if matches!(
					merge_mode,
					ComponentMergeMode::Append | ComponentMergeMode::Prepend
				) {
					bail!(
						"Unsupported merge mode for component removal: {:?}",
						merge_mode
					);
				}
				// User-driven explicit removal rather than reverting
				if component.hash.is_empty() {
					return self
						.remove_instance(&component.path, None, merge_mode, None, dest_dir)
						.await;
				} else if component.hash == SKIPPED_HASH {
					return Ok(());
				}

				let template_data = if matches!(
					merge_mode,
					ComponentMergeMode::MergeUnder
						| ComponentMergeMode::MergeOver
						| ComponentMergeMode::Skip
				) {
					Some(
						self.read_storage(&component.hash, storage_dir)
							.await?
							.with_context(|| {
								format!(
									"Component data not found in storage for hash: {}",
									component.hash
								)
							})?,
					)
				} else {
					None
				};
				let pretemplate_data = if let Some(pretemplate) = pretemplate_component {
					if pretemplate.hash == SKIPPED_HASH {
						None
					} else {
						Some(
							self.read_storage(&pretemplate.hash, storage_dir)
								.await?
								.with_context(|| {
									format!(
										"Pretemplate data not found in storage for hash: {}",
										pretemplate.hash
									)
								})?,
						)
					}
				} else {
					None
				};

				let mut subcomponent = Subcomponent {
					data: template_data.as_ref().map(Cow::Borrowed),
					component: DiscoveredComponent::new(component.path.clone()),
				};
				subcomponent.component.has_children = if template_data.is_some() {
					!self.explore(&subcomponent, false).await?.is_empty()
				} else {
					false
				};
				let mut pretemplate_subcomponent =
					pretemplate_data.as_ref().map(|data| Subcomponent {
						data: Some(Cow::Borrowed(data)),
						component: DiscoveredComponent::new(component.path.clone()),
					});
				if let Some(pretemplate) = &mut pretemplate_subcomponent {
					pretemplate.component.has_children =
						!self.explore(pretemplate, false).await?.is_empty();
				}

				self.revert_recursive(
					component,
					&subcomponent,
					pretemplate_component,
					pretemplate_subcomponent.as_ref(),
					storage_dir,
					dest_dir,
				)
				.await
			}
			ComponentLocation::Storage => {
				if component.hash == SKIPPED_HASH {
					Ok(())
				} else {
					self.remove_storage(&component.hash, storage_dir).await
				}
			}
		}
	}

	/// Discovers components in an instance directory at the given path
	async fn discover(
		&self,
		path: &str,
		instance_dir: &Path,
	) -> anyhow::Result<Vec<DiscoveredComponent>> {
		self.check_path(path)?;
		let data = self.read_instance(path, instance_dir).await?;
		if let Some(data) = data {
			let subcomponent = Subcomponent {
				data: Some(Cow::Owned(data)),
				component: DiscoveredComponent::new(path.to_string()),
			};
			let children = self.explore(&subcomponent, false).await?;
			Ok(children.into_iter().map(|child| child.component).collect())
		} else {
			Ok(Vec::new())
		}
	}

	/// Applies an edit to a component, either in storage or in an instance
	async fn edit(
		&mut self,
		component: &TemplateComponent,
		subpath: &str,
		edit: ComponentEdit,
		location: ComponentLocation,
		dest_dir: &Path,
		is_still_used: bool,
	) -> anyhow::Result<Option<TemplateComponent>> {
		self.check_path(&component.path)?;
		match location {
			ComponentLocation::Instance => {
				self.edit_instance(component, subpath, edit, dest_dir)
					.await?;
				Ok(None)
			}
			ComponentLocation::Storage => {
				self.edit_storage(component, subpath, edit, dest_dir, is_still_used)
					.await
			}
		}
	}

	/// Gets the contents of a component. Subpath is used for stored components.
	async fn get_contents(
		&self,
		component: &TemplateComponent,
		subpath: &str,
		location: ComponentLocation,
		dest_dir: &Path,
	) -> anyhow::Result<ComponentContents> {
		match location {
			ComponentLocation::Instance => self.get_contents_instance(component, dest_dir).await,
			ComponentLocation::Storage => {
				self.get_contents_storage(component, subpath, dest_dir)
					.await
			}
		}
	}
}

/// Used to represent child components for use in format implementations
pub struct Subcomponent<'a, Data: Clone> {
	/// The data of the subcomponent. Can be non-populated for performance.
	pub data: Option<Cow<'a, Data>>,
	/// Information about the subcomponent
	pub component: DiscoveredComponent,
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

#[cfg(test)]
mod test {
	use std::collections::HashSet;

	use super::*;

	#[derive(Default)]
	struct MockFormat {
		stored_paths: HashSet<String>,
		instance_paths: HashSet<String>,
		written_instance_paths: Vec<String>,
		removed_instance_paths: Vec<String>,
	}

	impl MockFormat {
		fn add_stored_path(&mut self, storage_dir: &Path, hash: &str) {
			let path = storage_dir.join(hash).to_string_lossy().into_owned();
			self.stored_paths.insert(path);
		}

		fn has_stored_path(&self, storage_dir: &Path, hash: &str) -> bool {
			let path = storage_dir.join(hash).to_string_lossy().into_owned();
			self.stored_paths.contains(&path)
		}
	}

	fn make_component(path: &str, hash: &str, merge_mode: ComponentMergeMode) -> TemplateComponent {
		TemplateComponent {
			path: path.to_string(),
			format: "mock".to_string(),
			plugin: None,
			name: None,
			merge_mode: Some(merge_mode),
			hash: hash.to_string(),
		}
	}

	#[async_trait::async_trait]
	impl ComponentFormatImpl for MockFormat {
		type Data = ();

		const DEFAULT_MERGE_MODE: ComponentMergeMode = ComponentMergeMode::MergeUnder;

		async fn hash_data(&mut self, _data: &Self::Data) -> String {
			"unit-hash".to_string()
		}

		async fn read_instance(
			&self,
			path: &str,
			_instance_dir: &Path,
		) -> anyhow::Result<Option<Self::Data>> {
			Ok(self
				.instance_paths
				.contains(&path.to_string())
				.then_some(()))
		}

		async fn write_instance(
			&mut self,
			path: &str,
			_data: &Self::Data,
			_instance_dir: &Path,
		) -> anyhow::Result<()> {
			self.instance_paths.insert(path.to_string());
			self.written_instance_paths.push(path.to_string());
			Ok(())
		}

		async fn read_storage(
			&self,
			hash: &str,
			storage_dir: &Path,
		) -> anyhow::Result<Option<Self::Data>> {
			Ok(self.has_stored_path(storage_dir, hash).then_some(()))
		}

		async fn write_storage(
			&mut self,
			hash: &str,
			_data: &Self::Data,
			storage_dir: &Path,
		) -> anyhow::Result<()> {
			self.add_stored_path(storage_dir, hash);
			Ok(())
		}

		async fn remove_instance(
			&mut self,
			path: &str,
			_hash: Option<&str>,
			_merge_mode: ComponentMergeMode,
			_pretemplate_component: Option<&TemplateComponent>,
			_instance_dir: &Path,
		) -> anyhow::Result<()> {
			self.instance_paths.remove(path);
			self.removed_instance_paths.push(path.to_string());
			Ok(())
		}

		async fn remove_storage(&mut self, hash: &str, storage_dir: &Path) -> anyhow::Result<()> {
			let path = storage_dir.join(hash).to_string_lossy().into_owned();
			self.stored_paths.remove(&path);
			Ok(())
		}

		async fn remove_subpath(
			&mut self,
			_data: &mut Self::Data,
			_subpath: &str,
		) -> anyhow::Result<()> {
			Ok(())
		}

		fn to_contents(
			&self,
			_data: &Self::Data,
			subpath: &str,
		) -> anyhow::Result<ComponentContents> {
			Ok(ComponentContents::Text(subpath.to_string()))
		}

		async fn edit_subpath_text(
			&mut self,
			_data: &mut Self::Data,
			_subpath: &str,
			_contents: String,
		) -> anyhow::Result<()> {
			Ok(())
		}

		async fn edit_subpath_control(
			&mut self,
			_data: &mut Self::Data,
			_subpath: &str,
			_contents: serde_json::Value,
		) -> anyhow::Result<()> {
			Ok(())
		}

		async fn explore<'c>(
			&self,
			_subcomponent: &'c Subcomponent<'c, Self::Data>,
			_populate_contents: bool,
		) -> anyhow::Result<Vec<Subcomponent<'c, Self::Data>>> {
			Ok(Vec::new())
		}
	}

	#[tokio::test]
	async fn existence_hash_and_save_use_the_format_primitives() {
		let mut format = MockFormat::default();
		let component = make_component("config", "", ComponentMergeMode::MergeUnder);
		format.instance_paths.insert("config".to_string());

		assert!(
			format
				.exists_in_instance("config", Path::new("instance"))
				.await
				.unwrap()
		);
		assert!(
			!format
				.exists_in_instance("missing", Path::new("instance"))
				.await
				.unwrap()
		);
		assert_eq!(
			format
				.hash_instance("config", Path::new("instance"))
				.await
				.unwrap(),
			"unit-hash"
		);
		assert!(
			format
				.hash_instance("missing", Path::new("instance"))
				.await
				.is_err()
		);

		assert_eq!(
			format
				.save(&component, Path::new("instance"), Path::new("storage"))
				.await
				.unwrap(),
			"unit-hash"
		);
		assert!(format.has_stored_path(Path::new("storage"), "unit-hash"));
		assert!(
			format
				.exists_in_storage("unit-hash", Path::new("storage"))
				.await
				.unwrap()
		);
		assert!(
			!format
				.exists_in_storage("missing", Path::new("storage"))
				.await
				.unwrap()
		);
	}

	#[tokio::test]
	async fn restore_handles_every_merge_mode_with_existing_and_missing_paths() {
		let modes = [
			ComponentMergeMode::Replace,
			ComponentMergeMode::MergeUnder,
			ComponentMergeMode::MergeOver,
			ComponentMergeMode::Skip,
			ComponentMergeMode::Append,
			ComponentMergeMode::Prepend,
		];

		for mode in modes {
			let mut format = MockFormat::default();
			format.add_stored_path(Path::new("storage"), "template-hash");
			let component = make_component("config", "template-hash", mode);
			let result = format
				.apply(
					&component,
					ComponentApplyMode::Restore,
					Path::new("storage"),
					Path::new("instance"),
				)
				.await
				.unwrap();

			assert!(format.instance_paths.contains("config"));
			assert!(result.is_none(), "mode {mode:?} had no pre-existing path");

			let mut format = MockFormat::default();
			format.add_stored_path(Path::new("storage"), "template-hash");
			format.instance_paths.insert("config".to_string());
			let result = format
				.apply(
					&component,
					ComponentApplyMode::Restore,
					Path::new("storage"),
					Path::new("instance"),
				)
				.await
				.unwrap();

			assert!(format.instance_paths.contains("config"));
			let expected_pretemplate_hash = if mode == ComponentMergeMode::Skip {
				SKIPPED_HASH
			} else {
				"unit-hash"
			};
			assert_eq!(
				result.unwrap().hash,
				expected_pretemplate_hash,
				"mode {mode:?}"
			);
			let expected_writes = if matches!(
				mode,
				ComponentMergeMode::Replace
					| ComponentMergeMode::MergeOver
					| ComponentMergeMode::Append
					| ComponentMergeMode::Prepend
			) {
				vec!["config".to_string()]
			} else {
				Vec::new()
			};
			assert_eq!(
				format.written_instance_paths, expected_writes,
				"mode {mode:?}"
			);
		}
	}

	#[tokio::test]
	async fn transfer_and_contents_use_storage_and_instance_locations() {
		let mut format = MockFormat::default();
		let component = make_component("config", "blob-hash", ComponentMergeMode::MergeUnder);
		format.add_stored_path(Path::new("source"), "blob-hash");

		format
			.transfer_storage(&component, Path::new("source"), Path::new("destination"))
			.await
			.unwrap();
		assert!(format.has_stored_path(Path::new("source"), "blob-hash"));
		assert!(format.has_stored_path(Path::new("destination"), "blob-hash"));

		format.instance_paths.insert("config".to_string());
		format.add_stored_path(Path::new("storage"), "blob-hash");
		assert!(matches!(
			format
				.get_contents_instance(&component, Path::new("instance"))
				.await
				.unwrap(),
			ComponentContents::Text(contents) if contents.is_empty()
		));
		assert!(matches!(
			format
				.get_contents_storage(&component, "leaf", Path::new("storage"))
				.await
				.unwrap(),
			ComponentContents::Text(contents) if contents == "leaf"
		));
	}

	#[tokio::test]
	async fn no_op_storage_edits_preserve_the_original_blob() {
		let mut format = MockFormat::default();
		let component = make_component("config", "unit-hash", ComponentMergeMode::MergeUnder);
		format.add_stored_path(Path::new("storage"), "unit-hash");

		for edit in [
			ComponentEdit::Text("value".to_string()),
			ComponentEdit::Control(serde_json::Value::Null),
			ComponentEdit::Remove,
		] {
			assert!(
				format
					.edit_storage(&component, "subpath", edit, Path::new("storage"), false)
					.await
					.unwrap()
					.is_none()
			);
			assert!(format.has_stored_path(Path::new("storage"), "unit-hash"));
		}
	}

	#[tokio::test]
	async fn removal_covers_all_merge_modes_and_pretemplate_restoration() {
		let modes = [
			ComponentMergeMode::Replace,
			ComponentMergeMode::MergeUnder,
			ComponentMergeMode::MergeOver,
			ComponentMergeMode::Skip,
			ComponentMergeMode::Append,
			ComponentMergeMode::Prepend,
		];

		for mode in modes {
			let mut format = MockFormat::default();
			let component = make_component("config", "unit-hash", mode);
			format.add_stored_path(Path::new("storage"), "unit-hash");
			format.instance_paths.insert("config".to_string());
			let result = format
				.remove(
					&component,
					None,
					ComponentLocation::Instance,
					Path::new("storage"),
					Path::new("instance"),
				)
				.await;

			if matches!(
				mode,
				ComponentMergeMode::Append | ComponentMergeMode::Prepend
			) {
				assert!(result.is_err(), "mode {mode:?}");
				assert!(format.instance_paths.contains("config"));
			} else {
				assert!(result.is_ok(), "mode {mode:?}");
				assert!(!format.instance_paths.contains("config"));
			}
		}

		let mut format = MockFormat::default();
		let component = make_component("config", "unit-hash", ComponentMergeMode::Replace);
		let pretemplate = make_component("config", "previous-hash", ComponentMergeMode::Replace);
		format.add_stored_path(Path::new("storage"), "unit-hash");
		format.add_stored_path(Path::new("storage"), "previous-hash");
		format.instance_paths.insert("config".to_string());
		format
			.remove(
				&component,
				Some(&pretemplate),
				ComponentLocation::Instance,
				Path::new("storage"),
				Path::new("instance"),
			)
			.await
			.unwrap();
		assert!(format.instance_paths.contains("config"));
		assert_eq!(format.written_instance_paths, vec!["config".to_string()]);

		let mut format = MockFormat::default();
		let component = make_component("config", "unit-hash", ComponentMergeMode::MergeUnder);
		let pretemplate = make_component("config", "previous-hash", ComponentMergeMode::MergeUnder);
		format.add_stored_path(Path::new("storage"), "unit-hash");
		format.add_stored_path(Path::new("storage"), "previous-hash");
		format.instance_paths.insert("config".to_string());
		format
			.remove(
				&component,
				Some(&pretemplate),
				ComponentLocation::Instance,
				Path::new("storage"),
				Path::new("instance"),
			)
			.await
			.unwrap();
		assert!(format.instance_paths.contains("config"));
		assert!(format.written_instance_paths.is_empty());
		assert!(format.removed_instance_paths.is_empty());

		let mut format = MockFormat::default();
		format.add_stored_path(Path::new("storage"), "unit-hash");
		format.instance_paths.insert("config".to_string());
		let component = make_component("config", "unit-hash", ComponentMergeMode::MergeOver);
		let pretemplate = make_component("config", "previous-hash", ComponentMergeMode::MergeOver);
		format.add_stored_path(Path::new("storage"), "previous-hash");
		format
			.remove(
				&component,
				Some(&pretemplate),
				ComponentLocation::Instance,
				Path::new("storage"),
				Path::new("instance"),
			)
			.await
			.unwrap();
		assert!(format.instance_paths.contains("config"));
		assert_eq!(format.written_instance_paths, vec!["config".to_string()]);
	}

	#[tokio::test]
	async fn storage_removal_and_skipped_components_are_no_ops_or_removals_as_appropriate() {
		let mut format = MockFormat::default();
		let component = make_component("config", "blob-hash", ComponentMergeMode::Skip);
		format.add_stored_path(Path::new("storage"), "blob-hash");
		format
			.remove(
				&component,
				None,
				ComponentLocation::Storage,
				Path::new("storage"),
				Path::new("instance"),
			)
			.await
			.unwrap();
		assert!(!format.has_stored_path(Path::new("storage"), "blob-hash"));

		let mut format = MockFormat::default();
		let skipped = make_component("config", SKIPPED_HASH, ComponentMergeMode::Skip);
		format.instance_paths.insert("config".to_string());
		format
			.remove(
				&skipped,
				None,
				ComponentLocation::Instance,
				Path::new("storage"),
				Path::new("instance"),
			)
			.await
			.unwrap();
		assert!(format.instance_paths.contains("config"));
	}
}

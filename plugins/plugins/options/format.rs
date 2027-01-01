use std::{borrow::Cow, collections::HashMap, path::Path};

use anyhow::{anyhow, bail};
use nitro_instance::template::{
	ComponentContents, ComponentEditMode, ComponentInfo, ComponentMergeMode, DiscoveredComponent,
	TemplateComponent,
	format::{ComponentFormatImpl, Subcomponent},
	structured::{
		apply_json_at_path, grab_json, hash_json, load_structured_data, parse_structured_path,
		remove_json_at_path, remove_structured_data, store_structured_data_with_hash,
		structured_component_info,
	},
};
use nitro_options::{
	client::{read_options_txt, write_options_txt},
	definition::{get_custom_keys, get_definition, get_definitions, get_section_definitions},
	server::{read_server_properties, write_server_properties},
};
use nitro_shared::{NitroIcon, Side, control::ControlSchema, versions::VersionInfo};
use serde_json::Value;

static CLIENT_SECTIONS: &[OptionSection] = &[
	OptionSection {
		id: "video",
		name: "Video Settings",
		description: "Options for video and display settings",
		icon: NitroIcon::Picture,
	},
	OptionSection {
		id: "control",
		name: "Control Options",
		description: "Options for controls and input devices",
		icon: NitroIcon::Controller,
	},
	OptionSection {
		id: "keybinds",
		name: "Keybinds",
		description: "Options for keybindings and shortcuts",
		icon: NitroIcon::Font,
	},
	OptionSection {
		id: "chat",
		name: "Chat Options",
		description: "Options for chat and messaging",
		icon: NitroIcon::SpeechBubble,
	},
	OptionSection {
		id: "sound",
		name: "Sound Options",
		description: "Options for sound and audio settings",
		icon: NitroIcon::Audio,
	},
	OptionSection {
		id: "skin",
		name: "Skin Options",
		description: "Options for skin and character appearance",
		icon: NitroIcon::User,
	},
	OptionSection {
		id: "stream",
		name: "Stream Options",
		description: "Options for streaming and broadcasting",
		icon: NitroIcon::Picture,
	},
];
static SERVER_SECTIONS: &[OptionSection] = &[
	OptionSection {
		id: "rcon",
		name: "RCON Options",
		description: "Options for remote console access",
		icon: NitroIcon::Play,
	},
	OptionSection {
		id: "query",
		name: "Server Query Options",
		description: "Options for server query settings",
		icon: NitroIcon::Globe,
	},
	OptionSection {
		id: "whitelist",
		name: "Whitelist Options",
		description: "Options for managing the server whitelist",
		icon: NitroIcon::Filter,
	},
	OptionSection {
		id: "datapack",
		name: "Datapack Options",
		description: "Options for datapacks",
		icon: NitroIcon::CurlyBraces,
	},
	OptionSection {
		id: "world",
		name: "World Options",
		description: "Options for world settings",
		icon: NitroIcon::Sun,
	},
	OptionSection {
		id: "resource_pack",
		name: "Resource Pack Options",
		description: "Options for resource packs",
		icon: NitroIcon::Palette,
	},
	OptionSection {
		id: "management",
		name: "Server Management Options",
		description: "Options for managing the server",
		icon: NitroIcon::Sword,
	},
];

struct OptionSection {
	id: &'static str,
	name: &'static str,
	description: &'static str,
	icon: NitroIcon,
}

pub struct OptionFormat {
	src_side: Side,
	dest_side: Side,
	src_version_info: VersionInfo,
	dest_version_info: VersionInfo,
	data_version: i32,
}

impl OptionFormat {
	pub fn new(
		src_side: Side,
		dest_side: Side,
		src_version_info: VersionInfo,
		dest_version_info: VersionInfo,
		data_version: i32,
	) -> Self {
		Self {
			src_side,
			dest_side,
			src_version_info,
			dest_version_info,
			data_version,
		}
	}

	fn sections(&self, side: Side) -> &'static [OptionSection] {
		match side {
			Side::Client => CLIENT_SECTIONS,
			Side::Server => SERVER_SECTIONS,
		}
	}

	fn section(&self, id: &str, side: Side) -> Option<&'static OptionSection> {
		self.sections(side).iter().find(|section| section.id == id)
	}

	fn section_definitions(
		&self,
		section: &OptionSection,
		side: Side,
	) -> Vec<&'static nitro_options::definition::OptionDefinition> {
		get_section_definitions(get_definitions(side), section.id)
	}

	fn option_definition(
		&self,
		path: &str,
		side: Side,
	) -> Option<&'static nitro_options::definition::OptionDefinition> {
		let (section_id, option_id) = path.split_once('/')?;
		self.section(section_id, side)?;
		let definitions = get_definitions(side);
		get_definition(definitions, &format!("{section_id}.{option_id}"))
	}

	fn root_option_definition(
		&self,
		id: &str,
		side: Side,
	) -> Option<&'static nitro_options::definition::OptionDefinition> {
		get_definition(get_definitions(side), id)
			.filter(|definition| definition.control.section.is_none())
	}

	fn option_key<'a>(
		&self,
		section: &OptionSection,
		definition: &'a nitro_options::definition::OptionDefinition,
	) -> &'a str {
		definition
			.control
			.id
			.strip_prefix(&format!("{}.", section.id))
			.unwrap_or(&definition.control.id)
	}

	fn section_data(
		&self,
		section: &OptionSection,
		keys: &HashMap<String, String>,
		side: Side,
		version_info: &VersionInfo,
	) -> Value {
		let mut values = serde_json::Map::new();
		for definition in self.section_definitions(section, side) {
			if let Some(value) = opt_for_value(definition.read_from_keys(keys, side, version_info))
			{
				values.insert(self.option_key(section, definition).to_string(), value);
			}
		}
		Value::Object(values)
	}

	fn keys(&self, instance_dir: &Path, side: Side) -> anyhow::Result<HashMap<String, String>> {
		match side {
			Side::Client => read_options_txt(&instance_dir.join("options.txt")),
			Side::Server => read_server_properties(&instance_dir.join("server.properties")),
		}
	}

	fn save_keys(
		&self,
		instance_dir: &Path,
		keys: HashMap<String, String>,
		side: Side,
	) -> anyhow::Result<()> {
		match side {
			Side::Client => write_options_txt(
				keys,
				&instance_dir.join("options.txt"),
				&Some(self.data_version),
			),
			Side::Server => write_server_properties(keys, &instance_dir.join("server.properties")),
		}
	}

	fn option_info(
		&self,
		path: String,
		name: String,
		description: Option<String>,
		icon: Option<NitroIcon>,
		value: &Value,
	) -> ComponentInfo {
		let mut info = structured_component_info(path, Some(name), value);
		if icon.is_some() {
			info.icon = icon;
		}
		if description.is_some() {
			info.description = description;
		}
		info.side = Some(self.dest_side);
		info
	}

	fn section_info(&self, section: &OptionSection, value: &Value) -> ComponentInfo {
		let mut info = self.option_info(
			section.id.to_string(),
			section.name.to_string(),
			Some(section.description.to_string()),
			Some(section.icon),
			value,
		);
		info.edit_mode = Some(ComponentEditMode::Explore);
		let option_count = value.as_object().map_or(0, serde_json::Map::len);
		info.preview = Some(format!(
			"{option_count} {}",
			if option_count == 1 {
				"option"
			} else {
				"options"
			}
		));
		info
	}

	fn exploration_children<'d>(
		&self,
		path: &str,
		data: &'d Value,
	) -> anyhow::Result<Vec<(ComponentInfo, Cow<'d, Value>, bool)>> {
		let mut children = Vec::new();
		match OptionPath::parse(path) {
			OptionPath::All => {
				let values = data
					.as_object()
					.ok_or_else(|| anyhow!("All options data must be an object"))?;
				for section in self.sections(self.dest_side) {
					let section_data = values
						.get(section.id)
						.map(|x| Cow::Borrowed(x))
						.unwrap_or_else(|| Cow::Owned(Value::Object(serde_json::Map::new())));
					if !section_data.is_object() {
						bail!("Option section data must be an object: {}", section.id);
					}
					let info = self.section_info(section, &section_data);
					children.push((info, section_data, true));
				}
				for definition in get_definitions(self.dest_side)
					.iter()
					.filter(|definition| definition.control.section.is_none())
				{
					if let Some(value) = values.get(&definition.control.id) {
						let info = self.option_info(
							definition.control.id.clone(),
							definition.control.name.clone(),
							definition.control.description.clone(),
							definition.control.icon,
							value,
						);
						children.push((info, Cow::Borrowed(value), false));
					}
				}
			}
			OptionPath::Section(section_id) => {
				if self.section(section_id, self.dest_side).is_none() {
					if self
						.root_option_definition(section_id, self.dest_side)
						.is_some()
					{
						return Ok(children);
					}
					bail!("Unknown option section or option: {section_id}");
				}
				let values = data
					.as_object()
					.ok_or_else(|| anyhow!("Option section data must be an object"))?;
				for (id, value) in values {
					if id.is_empty() || id.contains('/') {
						bail!("Option ID cannot be represented as a path: {id:?}");
					}
					let option_path = format!("{section_id}/{id}");
					let definition = self
						.option_definition(&option_path, self.dest_side)
						.ok_or_else(|| anyhow!("Unknown option: {option_path}"))?;
					let info = self.option_info(
						option_path,
						definition.control.name.clone(),
						definition.control.description.clone(),
						definition.control.icon,
						value,
					);
					children.push((info, Cow::Borrowed(value), false));
				}
			}
			OptionPath::Custom(None) => {
				let values = data
					.as_object()
					.ok_or_else(|| anyhow!("Custom option data must be an object"))?;
				for (key, value) in values {
					if key.is_empty() || key.contains('/') {
						bail!("Custom option key cannot be represented as a path: {key:?}");
					}
					let info =
						self.option_info(format!("custom/{key}"), key.clone(), None, None, value);
					children.push((info, Cow::Borrowed(value), false));
				}
			}
			OptionPath::Option(_) | OptionPath::Custom(Some(_)) => {}
		}
		children.sort_by_key(|(info, _, has_children)| (!*has_children, info.name.clone()));
		Ok(children)
	}

	fn exploration_contents(&self, path: &str, data: &Value) -> anyhow::Result<ComponentContents> {
		let contents = self.exploration_children(path, data)?;
		Ok(ComponentContents::Explore(
			contents.into_iter().map(|(info, _, _)| info).collect(),
		))
	}

	fn section_contents(
		&self,
		section: &OptionSection,
		data: &Value,
		subpath: &str,
	) -> anyhow::Result<ComponentContents> {
		if subpath.is_empty() {
			return self.exploration_contents(section.id, data);
		}

		let definition_path = format!(
			"{}/{}",
			section.id,
			subpath.split('/').next().unwrap_or_default()
		);
		let definition = self
			.option_definition(&definition_path, self.dest_side)
			.ok_or_else(|| anyhow!("Unknown option: {definition_path}"))?;
		let subpath = parse_structured_path(subpath)?;
		let value = grab_json(data, &subpath)
			.cloned()
			.or_else(|| definition.control.default.clone())
			.unwrap_or(Value::Null);
		Ok(ComponentContents::Control {
			schema: definition.control.schema.clone(),
			value,
		})
	}

	fn custom_contents(&self, data: &Value, subpath: &str) -> anyhow::Result<ComponentContents> {
		if subpath.is_empty() {
			return self.exploration_contents("custom", data);
		}

		let subpath = parse_structured_path(subpath)?;
		let value = grab_json(data, &subpath).cloned().unwrap_or(Value::Null);
		Ok(ComponentContents::Control {
			schema: ControlSchema::String { lowercase: false },
			value,
		})
	}

	fn option_contents(
		&self,
		definition: &nitro_options::definition::OptionDefinition,
		data: &Value,
		subpath: &str,
	) -> anyhow::Result<ComponentContents> {
		let subpath = parse_structured_path(subpath)?;
		let value = grab_json(data, &subpath)
			.cloned()
			.or_else(|| definition.control.default.clone())
			.unwrap_or(Value::Null);
		Ok(ComponentContents::Control {
			schema: definition.control.schema.clone(),
			value,
		})
	}
}

#[async_trait::async_trait]
impl ComponentFormatImpl for OptionFormat {
	type Data = Value;
	const DEFAULT_MERGE_MODE: ComponentMergeMode = ComponentMergeMode::MergeUnder;

	async fn hash_data(&mut self, data: &Self::Data) -> anyhow::Result<String> {
		Ok(hex::encode(hash_json(data)))
	}

	fn check_path(&self, path: &str) -> anyhow::Result<()> {
		if path.split('/').count() > 2 {
			bail!("Invalid option path: {}", path);
		}
		Ok(())
	}

	async fn read_instance(
		&self,
		path: &str,
		instance_dir: &Path,
	) -> anyhow::Result<Option<Self::Data>> {
		let path = OptionPath::parse(path);
		let keys = self.keys(instance_dir, self.src_side)?;
		let definitions = get_definitions(self.src_side);

		match path {
			OptionPath::Option(path) => {
				let Some(definition) = self.option_definition(path, self.src_side) else {
					return Ok(None);
				};
				Ok(opt_for_value(definition.read_from_keys(
					&keys,
					self.src_side,
					&self.src_version_info,
				)))
			}
			OptionPath::All => {
				let mut all_data = Value::Object(serde_json::Map::new());
				for definition in definitions.iter() {
					let path = parse_structured_path(&definition.control.id.replace('.', "/"))?;
					if let Some(value) = opt_for_value(definition.read_from_keys(
						&keys,
						self.src_side,
						&self.src_version_info,
					)) {
						apply_json_at_path(
							&value,
							&mut all_data,
							&path,
							ComponentMergeMode::Replace,
						)?;
					}
				}
				Ok(Some(all_data))
			}
			OptionPath::Section(section) => {
				if let Some(section) = self.section(section, self.src_side) {
					Ok(Some(self.section_data(
						section,
						&keys,
						self.src_side,
						&self.src_version_info,
					)))
				} else if let Some(definition) = self.root_option_definition(section, self.src_side)
				{
					Ok(opt_for_value(definition.read_from_keys(
						&keys,
						self.src_side,
						&self.src_version_info,
					)))
				} else {
					Ok(None)
				}
			}
			OptionPath::Custom(key) => {
				if let Some(key) = key {
					Ok(keys.get(key).cloned().map(Value::String))
				} else {
					let keys = get_custom_keys(definitions, &self.src_version_info, &keys);
					Ok(Some(Value::Object(
						keys.into_iter()
							.map(|(k, v)| (k, Value::String(v)))
							.collect(),
					)))
				}
			}
		}
	}

	async fn write_instance(
		&mut self,
		path: &str,
		data: &Self::Data,
		instance_dir: &Path,
	) -> anyhow::Result<()> {
		let path = OptionPath::parse(path);
		let mut keys = self.keys(instance_dir, self.dest_side)?;
		let definitions = get_definitions(self.dest_side);

		match path {
			OptionPath::Option(path) => {
				let Some(definition) = self.option_definition(path, self.dest_side) else {
					return Ok(());
				};
				definition.write_to_keys(data, &mut keys, self.dest_side, &self.dest_version_info);
			}
			OptionPath::Section(section) => {
				if let Some(section) = self.section(section, self.dest_side) {
					for definition in self.section_definitions(section, self.dest_side) {
						if let Some(value) = data.get(self.option_key(section, definition)) {
							definition.write_to_keys(
								value,
								&mut keys,
								self.dest_side,
								&self.dest_version_info,
							);
						}
					}
				} else if let Some(definition) =
					self.root_option_definition(section, self.dest_side)
				{
					definition.write_to_keys(
						data,
						&mut keys,
						self.dest_side,
						&self.dest_version_info,
					);
				}
			}
			OptionPath::All => {
				for definition in definitions.iter() {
					let path = parse_structured_path(&definition.control.id.replace(".", "/"))?;
					if let Some(value) = grab_json(data, &path) {
						definition.write_to_keys(
							value,
							&mut keys,
							self.dest_side,
							&self.dest_version_info,
						);
					}
				}
			}
			OptionPath::Custom(key) => {
				if let Some(key) = key {
					if let Some(value) = data.as_str() {
						keys.insert(key.to_string(), value.to_string());
					} else {
						keys.remove(key);
					}
				} else {
					if let Some(obj) = data.as_object() {
						for (k, v) in obj {
							if let Some(value) = v.as_str() {
								keys.insert(k.to_string(), value.to_string());
							} else {
								keys.remove(k);
							}
						}
					}
				}
			}
		}

		self.save_keys(instance_dir, keys, self.dest_side)
	}

	async fn read_storage(
		&self,
		hash: &str,
		storage_dir: &Path,
	) -> anyhow::Result<Option<Self::Data>> {
		load_structured_data(hash, storage_dir)
	}

	async fn write_storage(
		&mut self,
		hash: &str,
		data: &Self::Data,
		storage_dir: &Path,
	) -> anyhow::Result<()> {
		store_structured_data_with_hash(data, hash, storage_dir)
	}

	async fn remove_instance(&mut self, path: &str, instance_dir: &Path) -> anyhow::Result<()> {
		let path = OptionPath::parse(path);
		let mut keys = self.keys(instance_dir, self.dest_side)?;
		let definitions = get_definitions(self.dest_side);

		match path {
			OptionPath::Option(path) => {
				let Some(definition) = self.option_definition(path, self.dest_side) else {
					return Ok(());
				};
				definition.remove_from_keys(&mut keys, &self.dest_version_info);
			}
			OptionPath::Section(section) => {
				if let Some(section) = self.section(section, self.dest_side) {
					for definition in self.section_definitions(section, self.dest_side) {
						definition.remove_from_keys(&mut keys, &self.dest_version_info);
					}
				} else if let Some(definition) =
					self.root_option_definition(section, self.dest_side)
				{
					definition.remove_from_keys(&mut keys, &self.dest_version_info);
				}
			}
			OptionPath::All => {
				for def in definitions.iter() {
					def.remove_from_keys(&mut keys, &self.dest_version_info);
				}
			}
			OptionPath::Custom(key) => {
				if let Some(key) = key {
					keys.remove(key);
				} else {
					let custom_keys = get_custom_keys(definitions, &self.dest_version_info, &keys);
					for key in custom_keys.keys() {
						keys.remove(key);
					}
				}
			}
		}

		self.save_keys(instance_dir, keys, self.dest_side)
	}

	async fn remove_storage(&mut self, hash: &str, storage_dir: &Path) -> anyhow::Result<()> {
		remove_structured_data(hash, storage_dir)
	}

	async fn remove_subpath(&mut self, data: &mut Self::Data, subpath: &str) -> anyhow::Result<()> {
		let subpath = parse_structured_path(subpath)?;
		remove_json_at_path(data, &subpath);
		Ok(())
	}

	fn to_contents(
		&self,
		data: &Self::Data,
		subpath: &str,
		full_path: &str,
	) -> anyhow::Result<ComponentContents> {
		let path = OptionPath::parse(full_path);
		match path {
			OptionPath::Option(path) => {
				let Some(definition) = self.option_definition(path, self.dest_side) else {
					bail!("Unknown option: {path}");
				};
				self.option_contents(definition, data, subpath)
			}
			OptionPath::All => {
				if subpath.is_empty() {
					return self.exploration_contents(full_path, data);
				}

				let (first, rest) = subpath.split_once('/').unwrap_or((subpath, ""));
				if let Some(section) = self.section(first, self.dest_side) {
					let section_data = data
						.get(section.id)
						.cloned()
						.unwrap_or_else(|| Value::Object(serde_json::Map::new()));
					self.section_contents(section, &section_data, rest)
				} else if let Some(definition) = self.root_option_definition(first, self.dest_side)
				{
					self.option_contents(definition, data, subpath)
				} else {
					bail!("Unknown option section or option: {first}");
				}
			}
			OptionPath::Section(section) => {
				if let Some(section) = self.section(section, self.dest_side) {
					self.section_contents(section, data, subpath)
				} else if let Some(definition) =
					self.root_option_definition(section, self.dest_side)
				{
					self.option_contents(definition, data, subpath)
				} else {
					bail!("Unknown option section or option: {section}");
				}
			}
			OptionPath::Custom(None) => self.custom_contents(data, subpath),
			OptionPath::Custom(Some(_)) => {
				let subpath_parts = parse_structured_path(subpath)?;
				let value = grab_json(data, &subpath_parts)
					.cloned()
					.unwrap_or_else(|| data.clone());
				Ok(ComponentContents::Control {
					schema: ControlSchema::String { lowercase: false },
					value,
				})
			}
		}
	}

	async fn edit_subpath_text(
		&mut self,
		_data: &mut Self::Data,
		_subpath: &str,
		_contents: String,
	) -> anyhow::Result<()> {
		bail!("Text editing is not supported for option components")
	}

	async fn edit_subpath_control(
		&mut self,
		data: &mut Self::Data,
		subpath: &str,
		contents: Value,
	) -> anyhow::Result<()> {
		let subpath = parse_structured_path(subpath)?;
		apply_json_at_path(&contents, data, &subpath, ComponentMergeMode::Replace)
	}

	async fn explore<'c>(
		&self,
		subcomponent: &'c Subcomponent<'c, Self::Data>,
		_populate_contents: bool,
	) -> anyhow::Result<Vec<Subcomponent<'c, Self::Data>>> {
		let Some(data) = subcomponent.data.as_deref() else {
			bail!("Option component data is required for exploration");
		};

		let mut children = Vec::new();
		for (info, child_data, has_children) in
			self.exploration_children(&subcomponent.component.info.path, data)?
		{
			let mut component = DiscoveredComponent::new(info.path.clone());
			component.info = info;
			component.has_children = has_children;
			children.push(Subcomponent {
				data: Some(child_data),
				component,
			});
		}
		Ok(children)
	}

	// Overridden to set the side of the saved component
	async fn save(
		&mut self,
		component: &TemplateComponent,
		instance_dir: &Path,
		storage_dir: &Path,
	) -> anyhow::Result<TemplateComponent> {
		self.check_path(&component.path)?;
		if let Some(data) = self.read_instance(&component.path, instance_dir).await? {
			let hash = self.hash_data(&data).await?;
			self.write_storage(&hash, &data, storage_dir).await?;
			Ok(TemplateComponent {
				hash,
				side: Some(self.src_side),
				..component.clone()
			})
		} else {
			bail!(
				"Component data not found in instance for path: {}",
				component.path
			);
		}
	}
}

enum OptionPath<'a> {
	All,
	Section(&'a str),
	Option(&'a str),
	Custom(Option<&'a str>),
}

impl<'a> OptionPath<'a> {
	fn parse<'b>(path: &'b str) -> OptionPath<'b> {
		if path.is_empty() {
			return OptionPath::All;
		}

		let split = path.split_once('/');
		if let Some((section, option)) = split {
			if section == "custom" {
				OptionPath::Custom(Some(option))
			} else {
				OptionPath::Option(path)
			}
		} else {
			if path == "custom" {
				OptionPath::Custom(None)
			} else {
				OptionPath::Section(path)
			}
		}
	}
}

fn opt_for_value(value: Value) -> Option<Value> {
	if value.is_null() { None } else { Some(value) }
}

#[cfg(test)]
mod tests {
	use std::collections::HashSet;

	use super::*;

	fn client_format() -> OptionFormat {
		OptionFormat {
			src_side: Side::Client,
			dest_side: Side::Client,
			src_version_info: VersionInfo {
				version: "1.21".to_string(),
				versions: vec!["1.21".to_string()],
			},
			dest_version_info: VersionInfo {
				version: "1.21".to_string(),
				versions: vec!["1.21".to_string()],
			},
			data_version: 0,
		}
	}

	#[test]
	fn all_exploration_lists_sections_and_unsectioned_options_at_root() {
		let format = client_format();
		let data = serde_json::json!({
			"video": { "vsync": true },
			"difficulty": "normal"
		});

		let children = format.exploration_children("", &data).unwrap();
		assert_eq!(
			children
				.iter()
				.map(|(info, _, _)| info.path.as_str())
				.collect::<Vec<_>>(),
			vec![
				"chat",
				"control",
				"keybinds",
				"skin",
				"sound",
				"stream",
				"video",
				"difficulty"
			]
		);
		let video_section = children
			.iter()
			.find(|(info, _, _)| info.path == "video")
			.unwrap();
		assert_eq!(video_section.0.preview.as_deref(), Some("1 option"));
		let discovered_sections = children
			.iter()
			.filter(|(_, _, has_children)| *has_children)
			.map(|(info, _, _)| info.path.as_str())
			.collect::<HashSet<_>>();
		let defined_sections = get_definitions(Side::Client)
			.iter()
			.filter_map(|definition| definition.control.section.as_deref())
			.collect::<HashSet<_>>();

		assert_eq!(discovered_sections, defined_sections);
		assert!(
			children
				.iter()
				.any(|(info, _, has_children)| { info.path == "difficulty" && !has_children })
		);
		assert!(
			!children
				.iter()
				.any(|(info, _, _)| { info.path == "client_options/difficulty" })
		);

		let ComponentContents::Explore(contents) = format.to_contents(&data, "", "").unwrap()
		else {
			panic!("Expected all options to be explorable");
		};
		assert!(contents.iter().any(|info| info.path == "video"));
		assert!(contents.iter().any(|info| info.path == "difficulty"));

		let ComponentContents::Control { value, .. } =
			format.to_contents(&data, "difficulty", "").unwrap()
		else {
			panic!("Expected unsectioned options to be direct controls");
		};
		assert_eq!(value, Value::String("normal".to_string()));
	}

	#[test]
	fn section_and_custom_contents_expose_children_and_controls() {
		let format = client_format();
		let section_data = serde_json::json!({ "vsync": true });
		let ComponentContents::Explore(section_children) =
			format.to_contents(&section_data, "", "video").unwrap()
		else {
			panic!("Expected video options to be explorable");
		};
		assert!(
			section_children
				.iter()
				.any(|info| info.path == "video/vsync")
		);

		let ComponentContents::Control { schema, value } =
			format.to_contents(&section_data, "vsync", "video").unwrap()
		else {
			panic!("Expected VSync to be a control");
		};
		assert!(schema == ControlSchema::Boolean);
		assert_eq!(value, Value::Bool(true));

		let custom_data = serde_json::json!({ "custom.property": "raw" });
		let ComponentContents::Explore(custom_children) =
			format.to_contents(&custom_data, "", "custom").unwrap()
		else {
			panic!("Expected custom options to be explorable");
		};
		assert!(
			custom_children
				.iter()
				.any(|info| info.path == "custom/custom.property")
		);

		let ComponentContents::Control { schema, value } = format
			.to_contents(&custom_data, "custom.property", "custom")
			.unwrap()
		else {
			panic!("Expected a custom option to be a control");
		};
		assert!(schema == ControlSchema::String { lowercase: false });
		assert_eq!(value, Value::String("raw".to_string()));
	}
}

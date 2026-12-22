use std::{
	fs::File,
	io::BufReader,
	path::{Path, PathBuf},
	str::FromStr,
	vec,
};

use anyhow::{Context, bail};
use clap::Parser;
use nitro_instance::addon::{get_addon_dirs, get_resource_pack_dir};
use nitro_plugin::{
	api::wasm::{
		WASMPlugin,
		output::WASMPluginOutput,
		sys::{get_current_dir, get_data_dir},
	},
	control::{Control, ControlSchema},
	hook::hooks::{Popup, PopupButton},
	nitro_wasm_plugin,
};
use nitro_shared::{
	NitroIcon, Side,
	id::InstanceID,
	minecraft::AddonKind,
	output::{MessageContents, NitroOutput},
	versions::VersionInfo,
};
use wstd::{http::Client, runtime::block_on};
use zip::{ZipWriter, write::SimpleFileOptions};

use crate::template::{export_template, import_template};

mod template;

nitro_wasm_plugin!(main, "share");

fn main(plugin: &mut WASMPlugin) -> anyhow::Result<()> {
	plugin.subcommand(|arg| {
		let Some(subcommand) = arg.args.first().cloned() else {
			return Ok(());
		};

		// Trick the parser to give it the right bin name
		let it = std::iter::once(format!("nitro instance {subcommand}"))
			.chain(arg.args.into_iter().skip(1));

		match subcommand.as_str() {
			"share-addons" => {
				let cli = ShareAddons::try_parse_from(it)?;

				if cli.addons.is_empty() {
					bail!("No addon types specified");
				}

				let instance = arg
					.instances
					.get(&InstanceID::from(cli.instance.clone()))
					.context("Instance does not exist")?;
				let side = instance.side.context("Instance side missing")?;

				let inst_dir = if let Some(inst_dir) = &instance.dir {
					PathBuf::from(inst_dir)
				} else {
					let data_dir = get_data_dir();
					match side {
						Side::Client => data_dir
							.join("instances")
							.join(&cli.instance)
							.join(".minecraft"),
						Side::Server => data_dir.join("instances").join(&cli.instance),
					}
				};

				// Collect the necessary addon dirs
				let mut dirs = Vec::new();
				for addon_type in &cli.addons {
					let kind = addon_type.to_addon_kind();
					// For resource packs we have to check both resourcepacks and texturepacks
					if *addon_type == AddonType::ResourcePacks {
						dirs.push(get_resource_pack_dir(&inst_dir, side, false));
						dirs.push(get_resource_pack_dir(&inst_dir, side, true));
					} else {
						let version_info = VersionInfo {
							version: "foo".into(),
							versions: Vec::new(),
						};
						dirs.extend(get_addon_dirs(
							kind,
							side,
							&inst_dir,
							&[],
							instance.datapack_folder.as_ref().map(Path::new),
							&version_info,
						));
					}
				}

				// Create the zip file
				let output_filename = cli.output.unwrap_or_else(|| "addons.zip".into());
				// We have to canonicalize
				let output_path = get_current_dir().join(output_filename);
				let mut zip =
					ZipWriter::new(File::create(output_path).context("Failed to open zip file")?);
				for dir in dirs {
					if !dir.exists() {
						continue;
					}

					let read = dir.read_dir().context("Failed to read directory")?;
					for entry in read {
						let Ok(entry) = entry else {
							eprintln!("Failed to read addon");
							continue;
						};

						if !entry
							.file_type()
							.context("Failed to get file type")?
							.is_file()
						{
							continue;
						}

						let path = entry.path();

						// If there are multiple addon types, store them in separate subdirectories
						let target_path = if cli.addons.len() > 1 {
							let parent_name = path
								.parent()
								.expect("Should have a parent")
								.file_name()
								.expect("Should not be ..");

							PathBuf::from(parent_name)
								.join(path.file_name().expect("Should be a file"))
						} else {
							PathBuf::from(entry.path().file_name().expect("Should be a file"))
						};

						let target_path = target_path.to_string_lossy().to_string();

						zip.start_file(target_path, SimpleFileOptions::default())
							.context("Failed to start zip file")?;

						std::io::copy(&mut BufReader::new(File::open(path)?), &mut zip)
							.context("Failed to copy file to zip")?;
					}
				}

				println!("Addons zipped!");
			}
			"share" if arg.supercommand == Some("template".into()) => {
				let cli = ShareTemplate::try_parse_from(it)?;

				let client = Client::new();
				let code = block_on(export_template(&cli.template, &client))?;

				println!("Template code: {code}");
			}
			"use" if arg.supercommand == Some("template".into()) => {
				let cli = UseTemplate::try_parse_from(it)?;

				let client = Client::new();
				block_on(import_template(&cli.id, &cli.code, &client))?;

				println!("Template imported.");
			}
			other => bail!("Unknown subcommand {other}"),
		}

		Ok(())
	})?;

	plugin.get_popup(|arg| {
		if arg.id == "import_template" {
			Ok(Popup {
				plugin: "share".into(),
				title: "Import Template".into(),
				title_icon: "download".into(),
				controls: vec![
					Control {
						id: "code".into(),
						name: "Template Code".into(),
						icon: Some(NitroIcon::Font),
						description: Some("Paste the template code here".into()),
						schema: ControlSchema::String { lowercase: true },
						..Default::default()
					},
					Control {
						id: "id".into(),
						name: "Template ID".into(),
						icon: Some(NitroIcon::Hashtag),
						description: Some("Enter the unique ID for the new template".into()),
						schema: ControlSchema::String { lowercase: true },
						..Default::default()
					},
				],
				buttons: vec![
					PopupButton {
						title: "Cancel".into(),
						icon: "delete".into(),
						closes: true,
						..Default::default()
					},
					PopupButton {
						title: "Import".into(),
						icon: "download".into(),
						action: Some("import_template".into()),
						closes: true,
						active: true,
						..Default::default()
					},
				],
				..Default::default()
			})
		} else if arg.id == "export_template" {
			let Some(id) = arg.payload.related_id else {
				bail!("Code missing");
			};

			let client = Client::new();
			let code = block_on(export_template(&id, &client))?;

			Ok(Popup {
				plugin: "share".into(),
				title: "Export Template".into(),
				title_icon: "upload".into(),
				controls: vec![Control {
					id: "code".into(),
					name: "Template code".into(),
					icon: Some(NitroIcon::Font),
					description: Some(
						"Template has already been exported. Share this code with your friends!"
							.into(),
					),
					schema: ControlSchema::CopyButton { text: code },
					..Default::default()
				}],
				buttons: vec![PopupButton {
					title: "Finish".into(),
					icon: "check".into(),
					closes: true,
					active: true,
					..Default::default()
				}],
				..Default::default()
			})
		} else {
			bail!("Unknown popup id");
		}
	})?;

	plugin.custom_action(|arg| {
		let mut o = WASMPluginOutput::new();
		if arg.id == "import_template" {
			let Some(serde_json::Value::String(code)) = arg.control_state.get("code") else {
				bail!("Code missing");
			};

			let Some(serde_json::Value::String(id)) = arg.control_state.get("id") else {
				bail!("ID missing");
			};

			let client = Client::new();
			block_on(import_template(id, code, &client))?;

			o.display(MessageContents::Success("Template imported".into()));

			Ok(serde_json::Value::Null)
		} else {
			Ok(serde_json::Value::Null)
		}
	})?;

	Ok(())
}

#[derive(clap::Parser)]
struct ShareAddons {
	/// The instance to zip addons from
	instance: String,
	/// The types of addons to zip
	addons: Vec<AddonType>,
	/// The output filename
	#[arg(short, long)]
	output: Option<String>,
}

#[derive(clap::Parser)]
struct ShareTemplate {
	/// The template to share
	template: String,
}

#[derive(clap::Parser)]
struct UseTemplate {
	/// The template code you got from someone else
	code: String,
	/// The unique ID for the new template
	id: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AddonType {
	Mods,
	ResourcePacks,
	Plugins,
	Shaders,
}

impl FromStr for AddonType {
	type Err = &'static str;

	fn from_str(s: &str) -> Result<Self, Self::Err> {
		match s {
			"mods" | "mod" => Ok(Self::Mods),
			"resource_packs" | "resourcepacks" | "resource_pack" | "resourcepack" => {
				Ok(Self::ResourcePacks)
			}
			"plugins" | "plugin" => Ok(Self::Plugins),
			"shaders" | "shader" | "shaderpacks" | "shaderpack" | "shader_packs"
			| "shader_pack" => Ok(Self::Shaders),
			"datapacks" | "datapack" => Err("Datapacks are not supported by this plugin"),
			_ => Err("Unknown addon type"),
		}
	}
}

impl AddonType {
	fn to_addon_kind(self) -> AddonKind {
		match self {
			Self::Mods => AddonKind::Mod,
			Self::ResourcePacks => AddonKind::ResourcePack,
			Self::Plugins => AddonKind::Plugin,
			Self::Shaders => AddonKind::Shader,
		}
	}
}

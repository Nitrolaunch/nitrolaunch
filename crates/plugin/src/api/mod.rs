/// Version of the API for executable plugins
#[cfg(feature = "executable_api")]
pub mod executable;
/// Utilities for plugins to use
pub mod utils;
/// Version of the API for WASM plugins
#[cfg(any(feature = "wasm_api", target_family = "wasm"))]
pub mod wasm;

#[cfg(any(feature = "executable_api", feature = "wasm_api"))]
use crate::hook::Hook;
#[cfg(feature = "executable_api")]
use executable::{ExecutablePlugin, HookContext};
#[cfg(any(feature = "wasm_api", target_family = "wasm"))]
use wasm::WASMPlugin;

macro_rules! hook_interface {
	($name:ident, $name2:literal, $hook:ident, $arg:expr) => {
		#[cfg(feature = "executable_api")]
		impl ExecutablePlugin {
			#[doc = concat!("Bind to the ", $name2, " hook")]
			pub fn $name(
				&mut self,
				f: impl FnOnce(
					HookContext<$crate::hook::hooks::$hook>,
					<$crate::hook::hooks::$hook as Hook>::Arg,
				) -> anyhow::Result<<$crate::hook::hooks::$hook as Hook>::Result>,
			) -> anyhow::Result<()> {
				self.handle_hook::<$crate::hook::hooks::$hook>($arg, f)
			}
		}

		#[cfg(any(feature = "wasm_api", target_family = "wasm"))]
		impl WASMPlugin {
			#[doc = concat!("Bind to the ", $name2, " hook")]
			pub fn $name(
				&mut self,
				f: impl FnOnce(
					<$crate::hook::hooks::$hook as Hook>::Arg,
				) -> anyhow::Result<<$crate::hook::hooks::$hook as Hook>::Result>,
			) -> anyhow::Result<()> {
				self.handle_hook::<$crate::hook::hooks::$hook>($arg, f)
			}
		}
	};

	($name:ident, $name2:literal, $hook:ident) => {
		hook_interface!($name, $name2, $hook, Self::get_hook_arg);
	};
}

hook_interface!(on_load, "on_load", OnLoad, |_| Ok(()));
hook_interface!(start_worker, "start_worker", StartWorker, |_| Ok(()));
hook_interface!(subcommand, "subcommand", Subcommand);
hook_interface!(add_versions, "add_versions", AddVersions);
hook_interface!(on_instance_setup, "on_instance_setup", OnInstanceSetup);
hook_interface!(
	after_instance_setup,
	"after_instance_setup",
	AfterInstanceSetup
);
hook_interface!(on_instance_launch, "on_instance_launch", OnInstanceLaunch);
hook_interface!(
	while_instance_launch,
	"while_instance_launch",
	WhileInstanceLaunch
);
hook_interface!(on_instance_stop, "on_instance_stop", OnInstanceStop);
hook_interface!(update_world_files, "update_world_files", UpdateWorldFiles);
hook_interface!(
	custom_package_instruction,
	"custom_package_instruction",
	CustomPackageInstruction
);
hook_interface!(handle_auth, "handle_auth", HandleAuth);
hook_interface!(add_translations, "add_translations", AddTranslations);
hook_interface!(
	add_instance_transfer_formats,
	"add_instance_transfer_formats",
	AddInstanceTransferFormats
);
hook_interface!(export_instance, "export_instance", ExportInstance);
hook_interface!(import_instance, "import_instance", ImportInstance);
hook_interface!(check_migration, "check_migration", CheckMigration);
hook_interface!(migrate_instances, "migrate_instances", MigrateInstances);
hook_interface!(
	add_supported_loaders,
	"add_supported_loaders",
	AddSupportedLoaders
);
hook_interface!(remove_loader, "remove_loader", RemoveLoader);
hook_interface!(add_instances, "add_instances", AddInstances);
hook_interface!(add_templates, "add_templates", AddTemplates);
hook_interface!(
	add_custom_package_repositories,
	"add_custom_package_repositories",
	AddCustomPackageRepositories
);
hook_interface!(
	query_custom_package_repository,
	"query_custom_package_repository",
	QueryCustomPackageRepository
);
hook_interface!(
	search_custom_package_repository,
	"search_custom_package_repository",
	SearchCustomPackageRepository
);
hook_interface!(preload_packages, "preload_packages", PreloadPackages);
hook_interface!(
	sync_custom_package_repository,
	"sync_custom_package_repository",
	SyncCustomPackageRepository
);
hook_interface!(add_themes, "add_themes", AddThemes);
hook_interface!(custom_action, "custom_action", CustomAction);
hook_interface!(
	add_dropdown_buttons,
	"add_dropdown_buttons",
	AddDropdownButtons
);
hook_interface!(
	after_packages_installed,
	"after_packages_installed",
	AfterPackagesInstalled
);
hook_interface!(add_instance_icons, "add_instance_icons", AddInstanceIcons);
hook_interface!(
	get_loader_versions,
	"get_loader_versions",
	GetLoaderVersions
);
hook_interface!(add_account_types, "add_account_types", AddAccountTypes);
hook_interface!(add_java_types, "add_java_types", AddJavaTypes);
hook_interface!(
	install_custom_java,
	"install_custom_java",
	InstallCustomJava
);
hook_interface!(
	replace_instance_launch,
	"replace_instance_launch",
	ReplaceInstanceLaunch
);
hook_interface!(
	save_instance_config,
	"save_instance_config",
	SaveInstanceConfig
);
hook_interface!(
	save_template_config,
	"save_template_config",
	SaveTemplateConfig
);
hook_interface!(delete_instance, "delete_instance", DeleteInstance);
hook_interface!(delete_template, "delete_template", DeleteTemplate);
hook_interface!(get_instance_logs, "get_instance_logs", GetInstanceLogs);
hook_interface!(get_instance_log, "get_instance_log", GetInstanceLog);
hook_interface!(
	get_account_cosmetics,
	"get_account_cosmetics",
	GetAccountCosmetics
);
hook_interface!(upload_skin, "upload_skin", UploadSkin);
hook_interface!(activate_cape, "activate_cape", ActivateCape);
hook_interface!(
	add_skin_repositories,
	"add_skin_repositories",
	AddSkinRepositories
);
hook_interface!(
	search_skin_repository,
	"search_skin_repository",
	SearchSkinRepository
);
hook_interface!(
	add_instance_config_controls,
	"add_instance_config_controls",
	AddInstanceConfigControls
);
hook_interface!(
	add_plugin_config_controls,
	"add_plugin_config_controls",
	AddPluginConfigControls
);
hook_interface!(
	add_modpack_formats,
	"add_modpack_formats",
	AddModpackFormats
);
hook_interface!(install_modpack, "install_modpack", InstallModpack);
hook_interface!(get_popup, "get_popup", GetPopup);
hook_interface!(
	replace_instance_update,
	"replace_instance_update",
	ReplaceInstanceUpdate
);
hook_interface!(kill_instance, "kill_instance", KillInstance);
hook_interface!(
	get_instance_output,
	"get_instance_output",
	GetInstanceOutput
);
hook_interface!(
	send_instance_input,
	"send_instance_input",
	SendInstanceInput
);
hook_interface!(
	get_instance_status,
	"get_instance_status",
	GetInstanceStatus
);
hook_interface!(sync, "sync", Sync);
hook_interface!(
	add_component_formats,
	"add_component_formats",
	AddComponentFormats
);
hook_interface!(apply_components, "apply_components", ApplyComponents);
hook_interface!(remove_components, "remove_components", RemoveComponents);
hook_interface!(
	discover_components,
	"discover_components",
	DiscoverComponents
);
hook_interface!(inspect_components, "inspect_components", InspectComponents);
hook_interface!(
	get_component_contents,
	"get_component_contents",
	GetComponentContents
);
hook_interface!(edit_component, "edit_component", EditComponent);

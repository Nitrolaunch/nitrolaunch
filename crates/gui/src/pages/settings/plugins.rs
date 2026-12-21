use std::{rc::Rc, sync::Arc};

use freya::query::UseMutation;
use itertools::Itertools;
use nitrolaunch::{
	plugin_crate::control::ControlledConfig,
	shared::{loaders::Loader, util::open_link},
};

use crate::{
	components::{
		input::{control::Controls, select::Selected},
		tag::tag,
	},
	ops::{
		ConditionalQuery, ToastedMutation,
		plugin_results::FetchPluginControls,
		plugins::{
			DisablePlugin, EnablePlugin, FetchLocalPlugins, FetchPluginConfig, FetchPluginVersions,
			FetchRemotePlugins, InstallPlugin, PluginInfo, SavePluginConfig, UninstallPlugin,
			UpdateAllPlugins,
		},
	},
	prelude::*,
	state::ModalType,
	util::{PtrEq, assets::get_loader_icon},
};

#[derive(PartialEq)]
pub struct PluginsPage;

impl Component for PluginsPage {
	fn render(&self) -> impl IntoElement {
		let theme = use_theme();
		let front_state = use_front_state();
		let back_state = use_consume::<BackState>();
		let local_plugins = use_query(Query::new((), FetchLocalPlugins::new(back_state.clone())));
		let remote_plugins = use_query(Query::new((), FetchRemotePlugins::new(back_state.clone())));

		let install_mutation =
			use_mutation(Mutation::new(InstallPlugin::new(back_state.clone()).toast(
				&back_state,
				Some("Plugin installed"),
				"Failed to install plugin",
			)));
		let uninstall_mutation = use_mutation(Mutation::new(
			UninstallPlugin::new(back_state.clone()).toast(
				&back_state,
				Some("Plugin uninstalled"),
				"Failed to uninstall plugin",
			),
		));
		let enable_mutation =
			use_mutation(Mutation::new(EnablePlugin::new(back_state.clone()).toast(
				&back_state,
				Some("Plugin enabled"),
				"Failed to enable plugin",
			)));
		let disable_mutation =
			use_mutation(Mutation::new(DisablePlugin::new(back_state.clone()).toast(
				&back_state,
				Some("Plugin disabled"),
				"Failed to disable plugin",
			)));
		let save_mutation = use_mutation(Mutation::new(
			SavePluginConfig::new(back_state.clone()).toast(
				&back_state,
				Some("Configuration saved"),
				"Failed to save configuration",
			),
		));
		let update_all_mutation =
			use_mutation(Mutation::new(UpdateAllPlugins::new(back_state.clone())));

		let is_remote = use_state(|| false);

		let location_selector = InlineSelect::new(
			Selected::Single(*is_remote.read()),
			Rc::new(move |selected| {
				is_remote.clone().set(selected.single());
			}),
		)
		.child(SelectOption::new(false, "Installed", Some("folder")))
		.child(SelectOption::new(true, "Available", Some("globe")));

		let header = rect()
			.width(Size::fill())
			.cont()
			.child(segment(location_selector, 1.0))
			.child(segment(
				icon_text_button("download", "Import ZIP", &theme).on_press(move |_| {
					front_state.write().set_modal(Some(ModalType::ImportPlugin));
				}),
				1.0,
			))
			.maybe(!*is_remote.read(), |this| {
				let update_all_mutation = update_all_mutation.clone();
				this.child(segment(
					rect()
						.width(Size::fill())
						.cont()
						.main_align(Alignment::End)
						.child(
							icon_text_button("cycle", "Update all", &theme)
								.on_press(move |_| update_all_mutation.mutate(())),
						),
					1.0,
				))
			});

		let plugins = if *is_remote.read() {
			remote_plugins
				.read()
				.state()
				.ok()
				.cloned()
				.unwrap_or_default()
		} else {
			local_plugins
				.read()
				.state()
				.ok()
				.cloned()
				.unwrap_or_default()
		};
		let plugins = ScrollView::new().expanded().spacing(theme.gap).children(
			plugins
				.into_iter()
				.sorted_by_cached_key(|x| x.id.clone())
				.filter_map(|x| {
					let default = Vec::new();
					let local_plugins = local_plugins.read();
					let local_plugins = local_plugins.state();
					let is_local_too = local_plugins
						.ok()
						.unwrap_or(&default)
						.iter()
						.any(|p| p.id == x.id);
					if *is_remote.peek() && is_local_too {
						return None;
					}

					Some(
						PluginItem {
							info: NotEq(x),
							is_remote: *is_remote.peek(),
							install_mutation: NotEq(install_mutation.clone()),
							uninstall_mutation: NotEq(uninstall_mutation.clone()),
							enable_mutation: NotEq(enable_mutation.clone()),
							disable_mutation: NotEq(disable_mutation.clone()),
							save_mutation: NotEq(save_mutation.clone()),
						}
						.into_element(),
					)
				}),
		);
		let contents = rect()
			.width(Size::fill())
			.height(Size::flex(1.0))
			.child(plugins);

		rect()
			.expanded()
			.flex()
			.spacing(theme.gap2)
			.padding(theme.gap2)
			.child(header)
			.child(contents)
	}
}

#[derive(PartialEq)]
struct PluginItem {
	info: NotEq<PluginInfo>,
	is_remote: bool,
	install_mutation: NotEq<UseMutation<ToastedMutation<InstallPlugin>>>,
	uninstall_mutation: NotEq<UseMutation<ToastedMutation<UninstallPlugin>>>,
	enable_mutation: NotEq<UseMutation<ToastedMutation<EnablePlugin>>>,
	disable_mutation: NotEq<UseMutation<ToastedMutation<DisablePlugin>>>,
	save_mutation: NotEq<UseMutation<ToastedMutation<SavePluginConfig>>>,
}

impl Component for PluginItem {
	fn render(&self) -> impl IntoElement {
		let theme = use_theme();
		let front_state = use_front_state();
		let back_state = use_consume::<BackState>();
		let info = &self.info.0;

		let mut fetch_versions = use_state(|| false);
		let is_configuring = use_state(|| false);
		let config = use_state(|| ControlledConfig::default());
		let id = self.info.0.id.clone();
		let versions = use_query(ConditionalQuery::new(
			FetchPluginVersions::new(back_state.clone()).toast(
				&back_state,
				None,
				"Failed to fetch plugin versions",
			),
			*fetch_versions.read(),
			|| id.clone(),
		));

		let keys = if info.enabled {
			Some(self.info.0.id.clone())
		} else {
			None
		};
		let controls = use_query(Query::new(
			keys,
			FetchPluginControls::new(back_state.clone()),
		));
		let controls = controls.read();
		let controls = controls.state();
		let controls = controls.ok().cloned();
		let controls = controls.unwrap_or(PtrEq(Arc::default()));

		let keys = if *is_configuring.read() {
			Some(self.info.0.id.clone())
		} else {
			None
		};
		let config_query = use_query(Query::new(keys, FetchPluginConfig::new(back_state.clone())));
		let mut config2 = config.clone();
		use_side_effect(move || {
			if let Some(new_config) = config_query
				.read()
				.ok()
				.and_then(|x| x.as_ref().ok().cloned())
			{
				config2.set(new_config);
			}
		});

		let id = self.info.0.id.clone();
		let install_mutation = self.install_mutation.clone();
		let install = move |_: Event<PressEventData>| {
			install_mutation.0.mutate((id.clone(), None));
		};

		let is_disabled = !info.enabled && !self.is_remote;
		let ico = get_plugin_icon(&info.id);
		let (ico_fg, ico_bg, ico_tip) = if is_disabled {
			(theme.disabled, theme.bg, "Disabled")
		} else if info.is_official {
			(theme.success, theme.success_bg, "Official")
		} else {
			(theme.fg, theme.bg, "Unofficial")
		};
		let ico = rect()
			.width(Size::px(48.0))
			.height(Size::px(48.0))
			.center()
			.child(
				rect()
					.width(Size::px(32.0))
					.height(Size::px(32.0))
					.center()
					.background(ico_bg)
					.corner_radius(theme.round)
					.tip(&front_state, ico_tip)
					.color(ico_fg)
					.child(ico),
			);
		let name = info.meta.name.clone().unwrap_or_else(|| info.id.clone());

		let id = info.id.clone();
		let version_selector = Dropdown::new(
			Selected::Single(info.version.clone()),
			Rc::new(move |selected| {
				let version = selected.single().clone();
				install_mutation.0.mutate((id.clone(), version));
			}),
		)
		.hide_arrow()
		.header_width(Size::auto())
		.child(SelectOption::new(None, "Any", Some("tag")))
		.children(
			versions
				.read()
				.state()
				.ok()
				.cloned()
				.unwrap_or_default()
				.into_iter()
				.map(|v| SelectOption::new(Some(v.clone()), &v, Some("download"))),
		)
		.on_open_change(move |is_open| {
			if is_open {
				fetch_versions.set(true)
			}
		})
		.loading(!versions.read().state().is_ok())
		.maybe_child(
			!versions.read().state().is_ok() && info.version.is_some(),
			|| {
				SelectOption::new(
					info.version.clone(),
					info.version.as_deref().unwrap(),
					Some("tag"),
				)
			},
		);

		let id = info.id.clone();
		let documentation = info.meta.documentation.clone();
		let enable_mutation = self.enable_mutation.clone();
		let disable_mutation = self.disable_mutation.clone();
		let uninstall_mutation = self.uninstall_mutation.clone();
		let is_configuring2 = is_configuring.clone();
		let more_dropdown = Dropdown::new(
			Selected::Single(MoreDropdown::More),
			Rc::new(move |selected| match selected.single() {
				MoreDropdown::More => {}
				MoreDropdown::Documentation => {
					if let Some(doc) = &documentation {
						let _ = open_link(doc);
					}
				}
				MoreDropdown::Update => {
					install_mutation.0.mutate((id.clone(), None));
				}
				MoreDropdown::Configure => {
					is_configuring2.clone().set(true);
				}
				MoreDropdown::Enable => {
					enable_mutation.0.mutate(id.clone());
				}
				MoreDropdown::Disable => {
					disable_mutation.0.mutate(id.clone());
				}
				MoreDropdown::Uninstall => {
					uninstall_mutation.0.mutate(id.clone());
				}
			}),
		)
		.custom_header(SelectOption::new(MoreDropdown::More, "", Some("ellipsis")))
		.header_width(Size::auto())
		.hide_arrow()
		.options_width(180.0)
		.maybe_child(self.info.0.meta.documentation.is_some(), || {
			SelectOption::new(MoreDropdown::Documentation, "Documentation", Some("book"))
		})
		.maybe_child(!self.is_remote, || {
			SelectOption::new(MoreDropdown::Update, "Update", Some("cycle"))
		})
		.maybe_child(
			!self.is_remote && !controls.0.is_empty() && info.enabled,
			|| SelectOption::new(MoreDropdown::Configure, "Configure", Some("gear")),
		)
		.maybe_child(!self.is_remote && !info.enabled, || {
			SelectOption::new(MoreDropdown::Enable, "Enable", Some("check"))
		})
		.maybe_child(!self.is_remote && info.enabled, || {
			SelectOption::new(MoreDropdown::Disable, "Disable", Some("delete"))
		})
		.maybe_child(!self.is_remote, || {
			SelectOption::new(MoreDropdown::Uninstall, "Uninstall", Some("trash"))
		});

		let options = rect()
			.width(Size::flex(1.0))
			.height(Size::fill())
			.cont()
			.spacing(theme.gap2)
			.cross_align(Alignment::Center)
			.main_align(Alignment::End)
			.padding(Gaps::new(0.0, theme.gap2, 0.0, 0.0))
			.child(version_selector)
			.maybe(self.is_remote, |this| {
				this.child(icon_text_button("download", "Install", &theme).on_press(install))
			})
			.maybe(!self.is_remote, |this| this.child(more_dropdown));

		let header = rect()
			.width(Size::fill())
			.height(Size::px(48.0))
			.cont()
			.cross_align(Alignment::Center)
			.child(ico)
			.child(name)
			.maybe(is_disabled, |this| {
				this.child(tag(
					None::<Rect>,
					Some("Disabled"),
					theme.disabled,
					theme.item,
					theme.item,
					&theme,
				))
			})
			.child(
				segment(options, 1.0)
					.height(Size::fill())
					.main_align(Alignment::Center),
			);

		let description = info.meta.description.clone().unwrap_or_default();

		let id = self.info.0.id.clone();
		let save_mutation = self.save_mutation.clone();
		let config2 = config.clone();
		let mut is_configuring2 = is_configuring.clone();
		let save_button = icon_text_button("check", "Save", &theme)
			.active(&theme)
			.on_press(move |_| {
				let mut config = config2.read().clone();
				config.optimize();
				save_mutation.0.mutate((id.clone(), config.into_data()));
				is_configuring2.set(false);
			});
		let mut is_configuring2 = is_configuring.clone();
		let collapse_button = icon_button("delete", &theme).on_press(move |_| {
			is_configuring2.set(false);
		});

		rect()
			.width(Size::fill())
			.border(theme.border(theme.panel_border))
			.corner_radius(theme.round)
			.maybe(is_disabled, |this| this.color(theme.disabled))
			.child(header)
			.child(
				rect()
					.width(Size::fill())
					.padding(Gaps::new(0.0, theme.gap2, theme.gap2, theme.gap2))
					.maybe(!is_disabled, |this| this.color(theme.fg2))
					.child(description),
			)
			.maybe(*is_configuring.read(), |this| {
				this.child(
					rect()
						.width(Size::fill())
						.padding(theme.gap2)
						.border(border_top(theme.border, theme.panel_border))
						.child(
							rect()
								.width(Size::fill())
								.height(Size::px(300.0))
								.child(Controls {
									controls: controls.clone(),
									values: config.clone(),
									side: None,
								}),
						)
						.child(
							rect()
								.width(Size::fill())
								.cont()
								.padding(Gaps::new(theme.gap2, 0.0, 0.0, 0.0))
								.border(border_top(theme.border, theme.panel_border))
								.child(segment(save_button, 1.0))
								.child(collapse_button),
						),
				)
			})
	}
}

#[derive(PartialEq, Clone)]
enum MoreDropdown {
	More,
	Documentation,
	Update,
	Configure,
	Enable,
	Disable,
	Uninstall,
}

pub fn get_plugin_icon(plugin: &str) -> impl IntoElement {
	let image_icon = match plugin {
		"fabric_quilt" => Some(get_loader_icon(&Loader::Fabric)),
		"paper" => Some(get_loader_icon(&Loader::Paper)),
		"sponge" => Some(get_loader_icon(&Loader::Sponge)),
		_ => None,
	};

	if let Some(img) = image_icon {
		return img
			.width(Size::px(16.0))
			.height(Size::px(16.0))
			.into_element();
	}

	let icon_name = match plugin {
		"args" => "text",
		"automate" | "options" | "config_split" => "gear",
		"backup" => "download",
		"better_jsons" => "curly_braces",
		"cleanup" => "trash",
		"completions" => "font",
		"custom_files" => "folder",
		"docs" => "book",
		"doctor" => "heart",
		"extra_versions" => "curly_braces",
		"gamepad" => "controller",
		"glfw_fix" => "heart",
		"guardian" => "helmet",
		"lang" => "language",
		"multiply" => "honeycomb",
		"octane" => "lightning",
		"remote" => "globe",
		"share" => "popout",
		"server_restart" => "refresh",
		"shortcut" => "popout",
		"skin_stealer" => "multiple_users",
		"stats" => "graph",
		"themes" => "palette",
		"webtools" => "globe",
		"weld" => "link",
		_ if plugin.contains("transfer") => "cycle",
		_ => "box",
	};

	icon(icon_name, 16.0).into_element()
}

use std::rc::Rc;

use nitrolaunch::config_crate::{
	ConfigKind,
	template::{BASE_TEMPLATE_ID, TemplateConfig},
};

use crate::{
	components::{
		input::{select::Selected, tabs::SideTabs},
		tag::icon_text_tag,
	},
	ops::instance::{FetchInstanceOrTemplateConfig, InstanceOrTemplateConfigs},
	pages::config::ConfiguredItem,
	prelude::*,
	state::ModalType,
	util::assets::get_instance_icon,
};

#[derive(PartialEq)]
pub struct TemplatePage {
	pub id: String,
}

impl Component for TemplatePage {
	fn render(&self) -> impl IntoElement {
		let theme = use_theme();
		let front_state = use_front_state();
		let back_state = use_consume::<BackState>();
		let config_query = use_query(FetchInstanceOrTemplateConfig::new(
			ConfiguredItem {
				id: Some(self.id.clone()),
				ty: ConfigKind::Template,
				is_new: false,
			},
			back_state,
		));
		let config = use_state(TemplateConfig::default);

		let mut config2 = config;
		use_side_effect(move || {
			let config = config_query
				.read()
				.state()
				.ok()
				.cloned()
				.flatten()
				.unwrap_or(InstanceOrTemplateConfigs {
					main: TemplateConfig::default(),
					no_templates: TemplateConfig::default(),
				});
			config2.set(config.main);
		});

		let config = config.read();
		let is_deletable = self.id != BASE_TEMPLATE_ID
			&& (config.instance.is_deletable || config.instance.source_plugin.is_none());
		let is_editable = config.instance.is_editable || config.instance.source_plugin.is_none();

		let ico = if config.instance.icon.is_some() {
			ImageViewer::new(get_instance_icon(config.instance.icon.as_deref()))
				.width(Size::px(48.0))
				.height(Size::px(48.0))
				.corner_radius(theme.round2)
				.into_element()
		} else {
			icon("diagram", 36.0).into_element()
		};
		let ico = rect()
			.width(Size::px(80.0))
			.height(Size::px(80.0))
			.center()
			.child(ico);
		let name = config
			.instance
			.name
			.clone()
			.unwrap_or_else(|| self.id.clone());

		let id = self.id.clone();
		let front_state2 = front_state.clone();
		let configure_button = icon_text_button("gear", "Configure", &theme)
			.border_fill(theme.panel_border)
			.on_press(move |_| {
				front_state2
					.write()
					.set_modal(Some(ModalType::Configuration(ConfiguredItem {
						ty: ConfigKind::Template,
						id: Some(id.clone()),
						is_new: false,
					})));
			});

		let id = self.id.clone();
		let front_state2 = front_state.clone();
		let more_dropdown = Dropdown::new(
			Selected::Single(MoreOption::More),
			Rc::new(move |selected| match selected.single() {
				MoreOption::More => {}
				MoreOption::Delete => {
					front_state2
						.write()
						.set_modal(Some(ModalType::DeleteTemplate(id.clone())));
				}
			}),
		)
		.options_width(160.0)
		.align_options_right()
		.custom_header(SelectOption::new(
			MoreOption::More,
			"More",
			Some("ellipsis"),
		))
		.header_width(Size::auto())
		.hide_arrow()
		.panel_colorway()
		.maybe_child(is_deletable, || {
			SelectOption::new(MoreOption::Delete, "Delete", Some("trash"))
		});

		let controls = rect()
			.cont()
			.main_align(Alignment::End)
			.padding(Gaps::new(0.0, theme.gap3, 0.0, 0.0))
			.maybe(is_editable, |this| this.child(configure_button))
			.child(more_dropdown);

		let imported_tag = if config.instance.imported {
			Some(icon_text_tag("download", "Imported", &theme))
		} else {
			None
		};
		let plugin_tag = config.instance.source_plugin.as_ref().map(|plugin| {
			icon_text_tag("jigsaw", "Plugin", &theme)
				.tip(&front_state, &format!("Provided by plugin: {plugin}"))
		});
		let remote_tag = if config.instance.is_remote {
			Some(icon_text_tag("globe", "Remote", &theme))
		} else {
			None
		};

		let head = rect()
			.width(Size::fill())
			.height(Size::px(80.0))
			.cont()
			.cross_align(Alignment::Center)
			.border(border_bottom(theme.border, theme.panel_border))
			.child(ico)
			.child(
				rect()
					.width(Size::flex(1.0))
					.horizontal()
					.spacing(theme.gap2)
					.font_size(theme.font2)
					.font_weight(FontWeight::BOLD)
					.child(name)
					.maybe_child(imported_tag)
					.maybe_child(plugin_tag)
					.maybe_child(remote_tag),
			)
			.child(controls);

		let tab = use_state(|| Tab::Browse);
		let tabs = SideTabs::from_state(tab).child(SelectOption::new(
			Tab::Browse,
			"Browse",
			Some("honeycomb"),
		));
		let tabs = rect()
			.width(Size::flex(1.0))
			.height(Size::fill())
			.border(border_right(theme.border, theme.panel_border))
			.child(tabs);
		let contents = rect()
			.width(Size::flex(5.0))
			.height(Size::fill())
			.child(placeholder(
				"Template component browsing is not implemented yet.",
				&theme,
			));

		let body = rect()
			.width(Size::fill())
			.height(Size::flex(1.0))
			.flex()
			.horizontal()
			.child(tabs)
			.child(contents);

		rect().expanded().flex().child(head).child(body)
	}
}

#[derive(PartialEq, Clone)]
enum Tab {
	Browse,
}

#[derive(PartialEq, Clone)]
enum MoreOption {
	More,
	Delete,
}

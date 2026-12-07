use std::path::PathBuf;

use rfd::FileDialog;

use crate::{
	components::{
		dialog::modal::{Modal, ModalButton},
		misc::status_panel,
	},
	ops::plugins::ImportPlugin,
	prelude::*,
};

#[derive(PartialEq)]
pub struct ImportPluginModal;

impl Component for ImportPluginModal {
	fn render(&self) -> impl IntoElement {
		let theme = use_theme();
		let front_state = use_front_state();
		let back_state = use_consume::<BackState>();
		let import_mutation =
			use_mutation(Mutation::new(ImportPlugin::new(back_state.clone()).toast(
				&back_state,
				Some("Plugin imported"),
				"Failed to import plugin",
			)));
		let mut source_path = use_state(|| None::<PathBuf>);

		let path_label = source_path
			.read()
			.as_ref()
			.map(|path| path.to_string_lossy().to_string())
			.unwrap_or_else(|| "Choose a plugin ZIP…".into());
		let choose_file = icon_text_button("folder", &path_label, &theme)
			.width(Size::fill())
			.on_press(move |_| {
				spawn(async move {
					let selected_path = tokio::task::spawn_blocking(|| {
						FileDialog::new()
							.add_filter("ZIP archive", &["zip"])
							.pick_file()
					})
					.await
					.ok()
					.flatten();
					if let Some(selected_path) = selected_path {
						source_path.set(Some(selected_path));
					}
				});
			});

		let warning = status_panel(
			"Only import plugins you trust. Manually installed plugins are not verified.",
			theme.warning,
			&theme,
		)
		.width(Size::fill());

		let close_state = front_state.clone();
		let close = move |_| close_state.write().set_modal(None);
		let import_path = source_path;
		let front_state3 = front_state;
		let on_import = move |_| {
			let Some(path) = import_path.read().clone() else {
				front_state3
					.write()
					.toast(Toast::error("A plugin ZIP must be selected", None));
				return;
			};
			import_mutation.mutate(path);
		};

		Modal::new("Install Plugin From ZIP".into(), "download".into())
			.on_close(EventHandler::from(close))
			.cancel_button()
			.button(ModalButton {
				title: "Import".into(),
				icon: "check".into(),
				on_click: EventHandler::from(on_import),
				active: source_path.read().is_some(),
			})
			.maybe_child(true, || {
				rect()
					.width(Size::fill())
					.height(Size::fill())
					.vertical()
					.spacing(theme.gap2)
					.padding(theme.gap3)
					.child(warning)
					.child(choose_file)
			})
	}
}

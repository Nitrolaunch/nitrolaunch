use crate::{
	components::{
		dialog::modal::{Modal, ModalButton},
		misc::status_panel,
	},
	ops::instance::{DeleteInstance, FetchInstanceConfig},
	prelude::*,
	routing::Page,
};

#[derive(PartialEq)]
pub struct DeleteInstanceModal {
	pub id: String,
}

impl Component for DeleteInstanceModal {
	fn render(&self) -> impl IntoElement {
		let theme = use_theme();
		let front_state = use_front_state();
		let back_state = use_consume::<BackState>();

		let instance_config = use_query(FetchInstanceConfig::new(
			self.id.clone(),
			back_state.clone(),
		));
		let delete_instance_mutation = use_mutation(Mutation::new(
			DeleteInstance::new(back_state.clone()).toast(
				&back_state,
				Some("Instance deleted"),
				"Failed to delete instance",
			),
		));

		let mut is_migrated_linked = false;
		if let Some(instance_config) = instance_config.read().ok() {
			if let Ok(instance_config) = &*instance_config {
				if let Some(instance_config) = instance_config {
					is_migrated_linked =
						instance_config.main.imported && instance_config.main.has_custom_dir();
				}
			}
		}

		let unlink_id = self.id.clone();
		let delete_id = self.id.clone();
		let unlink_mutation = delete_instance_mutation.clone();
		let delete_mutation = delete_instance_mutation;
		let close_state = front_state.clone();
		let unlink_state = front_state.clone();
		let delete_state = front_state;

		let unlink_message =
			"Unlinking will remove the instance from the launcher without deleting its files";
		let delete_message = "Deleting will delete all the files as well, including saves. This action cannot be undone.";
		let migrate_message = if is_migrated_linked {
			"This instance was migrated and is still linked to its original directory. If you want to delete its files, do so from the original launcher."
		} else {
			unlink_message
		};

		Modal::new("Delete instance".into(), "trash".into())
			.on_close(move |_| close_state.write().set_modal(None))
			.maybe_child(true, || {
				rect()
					.expanded()
					.padding(theme.gap3)
					.spacing(theme.gap2)
					.child(status_panel(migrate_message, theme.warning, &theme).width(Size::fill()))
					.maybe(!is_migrated_linked, |this| {
						this.child(
							status_panel(delete_message, theme.error, &theme).width(Size::fill()),
						)
					})
					.maybe(is_migrated_linked, |this| {
						this.child(
							status_panel(migrate_message, theme.warning, &theme)
								.width(Size::fill()),
						)
					})
			})
			.cancel_button()
			.button(ModalButton {
				title: "Unlink".into(),
				icon: "link".into(),
				on_click: EventHandler::from(move |_| {
					unlink_mutation.mutate((unlink_id.clone(), true));
					unlink_state.write().set_modal(None);
					unlink_state.write().navigate(Page::Home);
				}),
				active: false,
			})
			.button(ModalButton {
				title: "Delete".into(),
				icon: "trash".into(),
				on_click: EventHandler::from(move |_| {
					delete_mutation.mutate((delete_id.clone(), false));
					delete_state.write().set_modal(None);
					delete_state.write().navigate(Page::Home);
				}),
				active: true,
			})
			.into_element()
	}
}

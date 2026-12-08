use crate::{
	components::dialog::modal::{Modal, ModalButton},
	ops::instance::DeleteInstance,
	prelude::*,
	routing::Page,
};

#[derive(PartialEq)]
pub struct DeleteInstanceModal {
	pub id: String,
}

impl Component for DeleteInstanceModal {
	fn render(&self) -> impl IntoElement {
		let front_state = use_front_state();
		let back_state = use_consume::<BackState>();
		let delete_instance_mutation = use_mutation(Mutation::new(
			DeleteInstance::new(back_state.clone()).toast(
				&back_state,
				Some("Instance deleted"),
				"Failed to delete instance",
			),
		));

		let unlink_id = self.id.clone();
		let delete_id = self.id.clone();
		let unlink_mutation = delete_instance_mutation.clone();
		let delete_mutation = delete_instance_mutation;
		let close_state = front_state.clone();
		let unlink_state = front_state.clone();
		let delete_state = front_state;

		Modal::new("Delete instance".into(), "trash".into())
			.on_close(move |_| close_state.write().set_modal(None))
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

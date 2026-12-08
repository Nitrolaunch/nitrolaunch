use std::sync::Arc;

use freya::radio::use_init_radio_station;
use nitrolaunch::instance::operations::{
	LOCAL_INSTANCE_OUTPUT_UPDATE_RATE, REMOTE_INSTANCE_OUTPUT_UPDATE_RATE,
};

use crate::{
	components::console::{Console, ConsoleImpl},
	ops::{
		instance::{FetchInstanceLogs, FetchInstanceOutput},
		launch::WriteInstanceInput,
	},
	prelude::*,
	state::FrontState,
	theme::THEME_FONT,
	util::{PtrEq, Shared},
};

#[derive(PartialEq)]
pub struct InstanceConsole {
	pub id: String,
	pub is_remote: bool,
	pub is_popout: bool,
}

impl Component for InstanceConsole {
	fn render(&self) -> impl IntoElement {
		let front_state = use_front_state();
		let back_state = use_consume::<BackState>();
		let selected_log = use_state::<Option<String>>(|| None);
		let byte_count = use_state::<u64>(|| 0);
		let mut process_id = use_state::<u32>(|| 0);
		let mut total_content = use_state::<Option<Arc<str>>>(|| None);
		let contents_query = use_query(FetchInstanceOutput::new(
			self.id.clone(),
			selected_log.read().clone(),
			*byte_count.read(),
			back_state.clone(),
		));
		let logs = use_query(Query::new(
			self.id.clone(),
			FetchInstanceLogs::new(back_state.clone()),
		));
		let write_input = use_mutation(Mutation::new(WriteInstanceInput::new(back_state.clone())));

		let update_rate = if self.is_remote {
			REMOTE_INSTANCE_OUTPUT_UPDATE_RATE
		} else {
			LOCAL_INSTANCE_OUTPUT_UPDATE_RATE
		};
		let contents_query2 = contents_query.clone();
		use_future(move || async move {
			loop {
				tokio::time::sleep(update_rate).await;
				contents_query2.invalidate();
			}
		});
		let contents_query2 = contents_query.clone();
		let mut byte_count2 = byte_count.clone();
		use_side_effect(move || {
			if let Some(new_content) = contents_query2.read().state().ok() {
				if let Some(new_content) = new_content {
					if *process_id.peek() != new_content.process_id {
						total_content.set(None);
						byte_count2.set(0);
						*process_id.write() = new_content.process_id;
						return;
					}
					let combined = total_content
						.peek()
						.as_ref()
						.unwrap_or(&Arc::default())
						.as_ref()
						.to_string() + &new_content.output;
					total_content.set(Some(combined.into()));
					*byte_count2.write() += new_content.output.len() as u64;
				}
			}
		});

		// Clear the console when the selected log changes
		let selected_log2 = selected_log.clone();
		let mut total_content2 = total_content.clone();
		let mut byte_count2 = byte_count.clone();
		use_side_effect(move || {
			let _ = selected_log2.read();
			total_content2.set(None);
			byte_count2.set(0);
		});

		let logs = logs.read().state().ok().cloned().unwrap_or_default();

		let id = self.id.clone();
		let console = Impl {
			instance_id: id.clone(),
			is_remote: self.is_remote,
			is_popout: self.is_popout,
			contents: total_content.read().cloned().map(PtrEq),
			log_files: PtrEq(logs),
			selected_log,
			is_loading: !contents_query.read().state().is_ok(),
			write_input: (move |command| {
				write_input.mutate((id.clone(), command));
			})
			.into(),
			back_state: Captured(back_state.clone()),
			front_state: Captured(front_state.clone()),
		};

		Console { console }
	}
}

#[derive(PartialEq, Clone)]
struct Impl {
	instance_id: String,
	is_remote: bool,
	is_popout: bool,
	contents: Option<PtrEq<str>>,
	log_files: PtrEq<[String]>,
	selected_log: State<Option<String>>,
	is_loading: bool,
	write_input: EventHandler<String>,
	front_state: Captured<Shared<FrontState>>,
	back_state: Captured<BackState>,
}

impl ConsoleImpl for Impl {
	fn contents(&self) -> Option<Arc<str>> {
		self.contents.as_ref().map(|x| x.0.clone())
	}

	fn is_loading(&self) -> bool {
		self.is_loading
	}

	fn get_log_files(&self) -> impl Iterator<Item = &String> {
		self.log_files.0.iter()
	}

	fn get_log_file(&self) -> Option<String> {
		self.selected_log.read().clone()
	}

	fn set_log_file(&self, file: Option<String>) {
		self.selected_log.clone().set(file);
	}

	fn input_fn(&self) -> Option<impl Fn(String) -> bool + 'static> {
		None::<Box<dyn Fn(String) -> bool>>
		// Disabled until we can make it work
		// let write_input = self.write_input.clone();
		// Some(move |mut text: String| {
		// 	text.push('\n');
		// 	write_input.call(text);
		// 	true
		// })
	}

	fn show_chat_option(&self) -> bool {
		true
	}

	fn can_popout(&self) -> bool {
		!self.is_popout
	}

	fn popout(&self) -> Option<WindowConfig> {
		let id = self.instance_id.clone();
		let is_remote = self.is_remote;

		let front_state = self.front_state.clone();
		let back_state = self.back_state.clone();
		let title = format!("Nitrolaunch Console - {}", self.instance_id);

		let window = WindowConfig::new(move || {
			use_init_radio_station::<(), FrontChannel>(|| ());
			use_provide_context(|| front_state.0.clone());
			use_provide_context(|| back_state.0.clone());
			let theme = use_theme();
			Platform::get()
				.set_window_title(Platform::get().current_window().id.into(), title.clone());

			rect()
				.expanded()
				.background(theme.bg)
				.color(theme.fg)
				.font_size(theme.font)
				.maybe(theme.font_family.is_some(), |this| {
					this.font_family(THEME_FONT)
				})
				.child(InstanceConsole {
					id: id.clone(),
					is_remote,
					is_popout: true,
				})
		})
		.with_title("");
		Some(window)
	}
}

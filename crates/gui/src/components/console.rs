use std::{rc::Rc, sync::Arc};

use crate::{
	components::input::{
		select::Selected,
		text::{TextInput, search_bar, transparent_text_input},
	},
	prelude::*,
	state::FrontState,
	util::{PtrEq, Shared},
};

#[derive(PartialEq)]
pub struct Console<C: ConsoleImpl> {
	pub console: C,
}

impl<C: ConsoleImpl> Component for Console<C> {
	fn render(&self) -> impl IntoElement {
		let theme = use_theme();
		let front_state = use_try_consume::<Shared<FrontState>>();

		// Used for reactivity
		let contents = use_reactive(&self.console.contents());
		let mut line_indexes = use_state::<Vec<(usize, usize)>>(Vec::new);
		let mut line_count = use_state::<usize>(|| 0);

		let ty = use_state::<Option<MessageType>>(|| None);
		let search = use_state(String::new);
		let input = use_state(String::new);
		let mut auto_scroll = use_state(|| true);

		let scroll_controller = use_scroll_controller(|| ScrollConfig::default());

		let mut scroll_controller2 = scroll_controller.clone();
		let console = self.console.clone();
		use_side_effect({
			move || {
				let ty = ty.read().clone();
				let search = search.read().clone();

				if let Some(contents) = &*contents.read() {
					let indexes =
						filtered_line_ranges(contents, ty.as_ref(), &search.to_uppercase());

					let count = indexes.len();
					line_indexes.set(indexes);
					line_count.set(count);

					// Autoscroll
					if console.get_log_file().is_none() && *auto_scroll.read() {
						scroll_controller2.scroll_to(ScrollPosition::End, Direction::Vertical);
					}
				} else {
					line_indexes.set(Vec::new());
					line_count.set(0);
				}
			}
		});

		let theme2 = theme.clone();
		let contents = match self.console.contents() {
			Some(contents) => {
				let indexes = line_indexes;
				VirtualScrollView::new_with_data_controlled(
					PtrEq(contents.clone()),
					move |item, contents| {
						let indexes_read = indexes.read();
						let line = if let Some((start, end)) = indexes_read.get(item.index) {
							contents.0.get(*start..*end).unwrap_or_default().trim_end()
						} else {
							""
						};

						format_line(line, &theme2)
					},
					scroll_controller,
				)
				.width(Size::fill())
				.height(Size::flex(1.0))
				.item_size(24.0)
				.length(*line_count.read())
				.into_element()
			}
			None => {
				let pholder = if self.console.is_loading() {
					"Loading..."
				} else {
					"No output available"
				};

				rect()
					.width(Size::fill())
					.height(Size::flex(1.0))
					.child(placeholder(pholder, &theme))
					.into_element()
			}
		};

		let input_fn = self.console.input_fn();
		let mut input2 = input;
		let contents = rect()
			.width(Size::fill())
			.height(Size::flex(1.0))
			.background(theme.bg)
			.border(theme.border(theme.panel_border))
			.padding(theme.gap2)
			.corner_radius(theme.round2)
			.flex()
			.child(contents)
			.maybe(
				input_fn.is_some() && self.console.get_log_file().is_none(),
				|this| {
					this.child(
						rect()
							.width(Size::fill())
							.height(Size::px(theme.input_height))
							.border(border_top(theme.border, theme.panel_border))
							.corner_radius(CornerRadius::new(0.0, 0.0, theme.round2, theme.round2))
							.padding(theme.gap)
							.cont()
							.child(transparent_text_input(input, &theme).on_submit(move |s| {
								let result = input_fn.as_ref().unwrap()(s);
								if result {
									input2.set(String::new());
								}
							})),
					)
				},
			);

		let ty_selector = Dropdown::new(
			Selected::Single(ty.read().clone()),
			Rc::new(move |new| {
				ty.clone().set(new.single());
			}),
		)
		.header_width(Size::auto())
		.child(SelectOption::new(None, "All Messages", Some("text")))
		.child(SelectOption::new(
			Some(MessageType::Error),
			"Errors",
			Some("error"),
		))
		.child(SelectOption::new(
			Some(MessageType::Warning),
			"Warnings",
			Some("warning"),
		))
		.child(SelectOption::new(
			Some(MessageType::Info),
			"Info",
			Some("info"),
		))
		.maybe_child(self.console.show_chat_option(), || {
			SelectOption::new(
				Some(MessageType::Chat),
				"Chat Messages",
				Some("speech_bubble"),
			)
		});

		let console2 = self.console.clone();
		let file_selector = Dropdown::new(
			Selected::Single(self.console.get_log_file()),
			Rc::new(move |new| {
				console2.set_log_file(new.single());
			}),
		)
		.header_width(Size::auto())
		.options_width(240.0)
		.child(SelectOption::new(None, "Current Output", Some("text")))
		.children(
			self.console
				.get_log_files()
				.map(|x| SelectOption::new(Some(x.clone()), x, Some("text"))),
		);

		let search = search_bar(TextInput::new(search), &theme);

		let (text, icon) = if *auto_scroll.read() {
			("Auto-Scroll", "check")
		} else {
			("Scroll To Bottom", "arrow_down")
		};
		let auto_scroll_button = icon_text_button(icon, text, &theme)
			.width(Size::fill())
			.maybe(*auto_scroll.peek(), |this| this.active(&theme))
			.on_press(move |_| {
				auto_scroll.toggle();
			});

		let console = self.console.clone();
		let platform = Platform::get();
		let popout_button = rect()
			.child(icon_button("popout", &theme))
			.maybe(front_state.is_some(), |this| {
				this.tip(front_state.as_ref().unwrap(), "Open in New Window")
			})
			.on_press({
				move |_| {
					let console = console.clone();
					let platform = platform.clone();
					spawn_in_window(async move {
						if let Some(config) = console.popout() {
							platform.launch_window(config).await;
						}
					});
				}
			});

		let header = rect()
			.width(Size::fill())
			.height(Size::px(theme.input_height))
			.cont()
			.child(segment(ty_selector, 1.0))
			.child(segment(search, 2.5))
			.child(file_selector)
			.maybe(self.console.get_log_file().is_none(), |this| {
				this.child(rect().child(auto_scroll_button).width(Size::px(150.0)))
			})
			.maybe(self.console.can_popout(), |this| this.child(popout_button));

		rect()
			.expanded()
			.flex()
			.padding(theme.gap2)
			.spacing(theme.gap)
			.child(header)
			.child(contents)
	}
}

fn format_line(line: &str, theme: &Theme) -> Element {
	let (left, ty, right, ty_color) = if let Some((left, right)) = line.split_once("ERROR") {
		(left, "ERROR", right, theme.error)
	} else if let Some((left, right)) = line.split_once("WARN") {
		(left, "WARN", right, theme.warning)
	} else if let Some((left, right)) = line.split_once("INFO") {
		(left, "INFO", right, theme.fg)
	} else {
		return clip_text(line)
			.height(Size::px(24.0))
			.font_family(theme.mono_font())
			.color(theme.fg3)
			.into_element();
	};

	rect()
		.width(Size::fill())
		.height(Size::px(24.0))
		.horizontal()
		.font_family(theme.mono_font())
		.child(label().text(left.to_string()).max_lines(1))
		.child(
			label()
				.text(ty)
				.color(ty_color)
				.font_weight(FontWeight::BOLD),
		)
		.child(
			paragraph()
				.spans_iter(format_section_codes(right, theme.fg3).into_iter())
				.max_lines(1)
				.width(Size::flex(1.0))
				.height(Size::px(24.0)),
		)
		.into_element()
}

#[derive(Clone, Copy)]
struct SectionStyle {
	color: Color,
	bold: bool,
	italic: bool,
	underline: bool,
	strikethrough: bool,
}

impl SectionStyle {
	fn new(color: Color) -> Self {
		Self {
			color,
			bold: false,
			italic: false,
			underline: false,
			strikethrough: false,
		}
	}

	fn span(self, text: String) -> Span<'static> {
		let mut span = Span::new(text).color(self.color);
		if self.bold {
			span = span.font_weight(FontWeight::BOLD);
		}
		if self.italic {
			span = span.font_slant(FontSlant::Italic);
		}
		if self.underline {
			span = span.text_decoration(TextDecoration::Underline);
		} else if self.strikethrough {
			span = span.text_decoration(TextDecoration::LineThrough);
		}
		span
	}
}

fn format_section_codes(text: &str, base_color: Color) -> Vec<Span<'static>> {
	let mut spans = Vec::new();
	let mut style = SectionStyle::new(base_color);
	let mut content = String::new();
	let mut chars = text.chars();

	while let Some(character) = chars.next() {
		if character != '§' {
			content.push(character);
			continue;
		}

		let Some(code) = chars.next() else {
			content.push(character);
			break;
		};
		let Some(new_style) = section_style(code, style, base_color) else {
			content.push(character);
			content.push(code);
			continue;
		};

		if !content.is_empty() {
			spans.push(style.span(std::mem::take(&mut content)));
		}
		style = new_style;
	}

	if !content.is_empty() {
		spans.push(style.span(content));
	}
	spans
}

fn section_style(code: char, current: SectionStyle, base_color: Color) -> Option<SectionStyle> {
	let color = match code.to_ascii_lowercase() {
		'0' => Some((0, 0, 0)),
		'1' => Some((0, 0, 170)),
		'2' => Some((0, 170, 0)),
		'3' => Some((0, 170, 170)),
		'4' => Some((170, 0, 0)),
		'5' => Some((170, 0, 170)),
		'6' => Some((255, 170, 0)),
		'7' => Some((170, 170, 170)),
		'8' => Some((85, 85, 85)),
		'9' => Some((85, 85, 255)),
		'a' => Some((85, 255, 85)),
		'b' => Some((85, 255, 255)),
		'c' => Some((255, 85, 85)),
		'd' => Some((255, 85, 255)),
		'e' => Some((255, 255, 85)),
		'f' => Some((255, 255, 255)),
		_ => None,
	};
	if let Some(color) = color {
		return Some(SectionStyle::new(color.into()));
	}

	let mut style = current;
	match code.to_ascii_lowercase() {
		'k' => {} // Obfuscated text has no equivalent in the GUI renderer.
		'l' => style.bold = true,
		'm' => style.strikethrough = true,
		'n' => style.underline = true,
		'o' => style.italic = true,
		'r' => style = SectionStyle::new(base_color),
		_ => return None,
	}
	Some(style)
}

pub trait ConsoleImpl: PartialEq + Clone + 'static {
	fn contents(&self) -> Option<Arc<str>>;

	fn is_loading(&self) -> bool {
		false
	}

	fn get_log_files(&self) -> impl Iterator<Item = &String>;

	fn get_log_file(&self) -> Option<String>;

	fn set_log_file(&self, file: Option<String>);

	fn input_fn(&self) -> Option<impl Fn(String) -> bool + 'static> {
		None::<Box<dyn Fn(String) -> bool>>
	}

	fn show_chat_option(&self) -> bool {
		false
	}

	fn can_popout(&self) -> bool {
		false
	}

	fn popout(&self) -> Option<WindowConfig> {
		None
	}
}

#[derive(PartialEq, Clone)]
enum MessageType {
	Info,
	Warning,
	Error,
	Chat,
}

fn line_matches_ty(line: &str, ty: Option<&MessageType>, uppercase_buf: &mut String) -> bool {
	match ty {
		None => true,
		Some(ty) => {
			if ty == &MessageType::Chat {
				line.contains("[CHAT]")
			} else {
				line_type(line, uppercase_buf).as_ref() == Some(ty)
			}
		}
	}
}

fn filtered_line_ranges(
	contents: &str,
	ty: Option<&MessageType>,
	search: &str,
) -> Vec<(usize, usize)> {
	let mut starts = Vec::new();
	starts.push(0);

	for (i, ch) in contents.char_indices() {
		if ch == '\n' {
			starts.push(i + 1);
		}
	}

	let mut ranges = Vec::new();
	let mut uppercase_buf = String::new();
	for (i, start) in starts.iter().copied().enumerate() {
		let end = starts.get(i + 1).copied().unwrap_or(contents.len());
		let line = contents.get(start..end).unwrap_or_default().trim_end();

		if (search.is_empty() || line.to_uppercase().contains(search))
			&& line_matches_ty(line, ty, &mut uppercase_buf)
		{
			ranges.push((start, end));
		}
	}

	ranges
}

fn line_type(line: &str, uppercase_buf: &mut String) -> Option<MessageType> {
	uppercase_buf.clear();
	if line.len() > 32 {
		uppercase_buf.push_str(&line[..32]);
	} else {
		uppercase_buf.push_str(line);
	}
	uppercase_buf.make_ascii_uppercase();

	if uppercase_buf.contains("ERROR") || uppercase_buf.contains("[ERR]") {
		Some(MessageType::Error)
	} else if uppercase_buf.contains("WARN") {
		Some(MessageType::Warning)
	} else if uppercase_buf.contains("INFO") {
		Some(MessageType::Info)
	} else {
		None
	}
}

#[cfg(test)]
mod tests {
	use super::{Color, FontWeight, MessageType, filtered_line_ranges, format_section_codes};

	#[test]
	fn chat_filter_keeps_matching_lines_separate() {
		let contents = "before\n[CHAT] first\nbetween\n[CHAT] second\nafter";
		let ranges = filtered_line_ranges(contents, Some(&MessageType::Chat), "");
		let lines = ranges
			.into_iter()
			.map(|(start, end)| contents[start..end].trim_end())
			.collect::<Vec<_>>();

		assert_eq!(lines, ["[CHAT] first", "[CHAT] second"]);
	}

	#[test]
	fn section_format_codes_are_removed_and_style_the_following_text() {
		let spans = format_section_codes("plain §cerror §lbold§r reset", Color::WHITE);
		let text = spans
			.iter()
			.map(|span| span.text.as_ref())
			.collect::<String>();

		assert_eq!(text, "plain error bold reset");
		assert!(spans.iter().any(|span| span.text == "bold"
			&& span.text_style_data.font_weight == Some(FontWeight::BOLD)));
	}

	#[test]
	fn unknown_section_codes_remain_visible() {
		let spans = format_section_codes("literal §x", Color::WHITE);
		let text = spans
			.iter()
			.map(|span| span.text.as_ref())
			.collect::<String>();

		assert_eq!(text, "literal §x");
	}
}

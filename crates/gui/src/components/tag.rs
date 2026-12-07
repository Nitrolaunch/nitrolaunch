use nitrolaunch::shared::loaders::Loader;

use crate::{prelude::*, util::assets::get_loader_icon};

/// Simple string tag
pub fn text_tag(text: &str, theme: &Theme) -> Rect {
	tag(
		None::<Rect>,
		Some(text),
		theme.fg,
		theme.item_border,
		theme.item,
		theme,
	)
}

/// Simple string tag with an icon
pub fn icon_text_tag(ico: &str, text: &str, theme: &Theme) -> Rect {
	tag(
		Some(icon(ico, 12.0).into_element()),
		Some(text),
		theme.fg,
		theme.item_border,
		theme.item,
		theme,
	)
}

/// Tag for a repository
pub fn repo_tag(repo: &str, compact: bool, back_state: &BackState, theme: &Theme) -> Rect {
	let meta = back_state.repos().get(repo).cloned().unwrap_or_default();

	let name = meta.name.as_deref().unwrap_or(repo);
	let name = if compact { None } else { Some(name) };
	let fg = meta
		.text_color
		.as_deref()
		.and_then(Color::from_hex)
		.unwrap_or(theme.bg);
	let bg = meta
		.color
		.as_deref()
		.and_then(Color::from_hex)
		.unwrap_or(theme.fg2);
	let ico = meta
		.icon
		.as_deref()
		.map(|x| {
			SvgViewer::new(Bytes::from(x.as_bytes().to_vec()))
				.width(Size::px(14.0))
				.height(Size::px(14.0))
		})
		.unwrap_or(icon("box", 12.0));

	if compact {
		rect().child(ico.color(bg))
	} else {
		tag(Some(ico.into_element()), name, fg, bg, bg, theme)
	}
}

/// Tag for a loader
pub fn loader_tag(loader: &Loader, compact: bool, theme: &Theme) -> Rect {
	let name = if compact {
		None
	} else {
		Some(loader.to_string())
	};
	let ico = get_loader_icon(loader)
		.width(Size::px(14.0))
		.height(Size::px(14.0));
	let fg = theme.fg;
	let bg = if compact {
		Color::TRANSPARENT
	} else {
		theme.item
	};

	tag(Some(ico), name.as_deref(), fg, bg, bg, theme)
}

/// Tag element
pub fn tag(
	icon: Option<impl IntoElement>,
	text: Option<&str>,
	fg: impl Into<Color>,
	border: impl Into<Color>,
	bg: impl Into<Color>,
	theme: &Theme,
) -> Rect {
	let fg = fg.into();
	let border = border.into();
	let bg = bg.into();
	rect()
		.height(Size::px(22.0))
		.center()
		.horizontal()
		.spacing(theme.gap)
		.padding(Gaps::new(0.0, theme.gap, 0.0, theme.gap))
		.color(fg)
		.border(theme.border(border))
		.background(bg)
		.corner_radius(theme.round)
		.font_size(12.0)
		.maybe_child(icon)
		.maybe_child(text.map(|x| {
			label()
				.text(x.to_string())
				.font_weight(FontWeight::BOLD)
				.max_lines(1)
		}))
}

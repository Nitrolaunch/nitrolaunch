use std::fmt::Display;

use crate::util::ToInt;
#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

static KEYBIND_REGISTRY: &[(Keybind, &str, Option<i32>)] = &[
	(Keybind::Unbound, "key.keyboard.unknown", Some(0)),
	(Keybind::MouseLeft, "key.mouse.left", Some(-100)),
	(Keybind::MouseRight, "key.mouse.right", Some(-99)),
	(Keybind::MouseMiddle, "key.mouse.middle", Some(-98)),
	(Keybind::Mouse4, "key.mouse.4", Some(-97)),
	(Keybind::Mouse5, "key.mouse.5", Some(-96)),
	(Keybind::Mouse6, "key.mouse.6", Some(-95)),
	(Keybind::Mouse7, "key.mouse.7", Some(-94)),
	(Keybind::Mouse8, "key.mouse.8", Some(-93)),
	(Keybind::Num0, "key.keyboard.0", Some(11)),
	(Keybind::Num1, "key.keyboard.1", Some(2)),
	(Keybind::Num2, "key.keyboard.2", Some(3)),
	(Keybind::Num3, "key.keyboard.3", Some(4)),
	(Keybind::Num4, "key.keyboard.4", Some(5)),
	(Keybind::Num5, "key.keyboard.5", Some(6)),
	(Keybind::Num6, "key.keyboard.6", Some(7)),
	(Keybind::Num7, "key.keyboard.7", Some(8)),
	(Keybind::Num8, "key.keyboard.8", Some(9)),
	(Keybind::Num9, "key.keyboard.9", Some(10)),
	(Keybind::A, "key.keyboard.a", Some(30)),
	(Keybind::B, "key.keyboard.b", Some(48)),
	(Keybind::C, "key.keyboard.c", Some(46)),
	(Keybind::D, "key.keyboard.d", Some(32)),
	(Keybind::E, "key.keyboard.e", Some(18)),
	(Keybind::F, "key.keyboard.f", Some(33)),
	(Keybind::G, "key.keyboard.g", Some(34)),
	(Keybind::H, "key.keyboard.h", Some(35)),
	(Keybind::I, "key.keyboard.i", Some(23)),
	(Keybind::J, "key.keyboard.j", Some(36)),
	(Keybind::K, "key.keyboard.k", Some(37)),
	(Keybind::L, "key.keyboard.l", Some(38)),
	(Keybind::M, "key.keyboard.m", Some(50)),
	(Keybind::N, "key.keyboard.n", Some(49)),
	(Keybind::O, "key.keyboard.o", Some(24)),
	(Keybind::P, "key.keyboard.p", Some(25)),
	(Keybind::Q, "key.keyboard.q", Some(16)),
	(Keybind::R, "key.keyboard.r", Some(19)),
	(Keybind::S, "key.keyboard.s", Some(31)),
	(Keybind::T, "key.keyboard.t", Some(20)),
	(Keybind::U, "key.keyboard.u", Some(22)),
	(Keybind::V, "key.keyboard.v", Some(47)),
	(Keybind::W, "key.keyboard.w", Some(17)),
	(Keybind::X, "key.keyboard.x", Some(45)),
	(Keybind::Y, "key.keyboard.y", Some(21)),
	(Keybind::Z, "key.keyboard.z", Some(44)),
	(Keybind::F1, "key.keyboard.f1", Some(59)),
	(Keybind::F2, "key.keyboard.f2", Some(60)),
	(Keybind::F3, "key.keyboard.f3", Some(61)),
	(Keybind::F4, "key.keyboard.f4", Some(62)),
	(Keybind::F5, "key.keyboard.f5", Some(63)),
	(Keybind::F6, "key.keyboard.f6", Some(64)),
	(Keybind::F7, "key.keyboard.f7", Some(65)),
	(Keybind::F8, "key.keyboard.f8", Some(66)),
	(Keybind::F9, "key.keyboard.f9", Some(67)),
	(Keybind::F10, "key.keyboard.f10", Some(68)),
	(Keybind::F11, "key.keyboard.f11", Some(87)),
	(Keybind::F12, "key.keyboard.f12", Some(88)),
	(Keybind::F13, "key.keyboard.f13", Some(100)),
	(Keybind::F14, "key.keyboard.f14", Some(101)),
	(Keybind::F15, "key.keyboard.f15", Some(102)),
	(Keybind::F16, "key.keyboard.f16", None),
	(Keybind::F17, "key.keyboard.f17", None),
	(Keybind::F18, "key.keyboard.f18", None),
	(Keybind::F19, "key.keyboard.f19", None),
	(Keybind::F20, "key.keyboard.f20", None),
	(Keybind::F21, "key.keyboard.f21", None),
	(Keybind::F22, "key.keyboard.f22", None),
	(Keybind::F23, "key.keyboard.f23", None),
	(Keybind::F24, "key.keyboard.f24", None),
	(Keybind::F25, "key.keyboard.f25", None),
	(Keybind::NumLock, "key.keyboard.num.lock", Some(69)),
	(Keybind::Numpad0, "key.keyboard.keypad.0", Some(82)),
	(Keybind::Numpad1, "key.keyboard.keypad.1", Some(79)),
	(Keybind::Numpad2, "key.keyboard.keypad.2", Some(80)),
	(Keybind::Numpad3, "key.keyboard.keypad.3", Some(81)),
	(Keybind::Numpad4, "key.keyboard.keypad.4", Some(75)),
	(Keybind::Numpad5, "key.keyboard.keypad.5", Some(76)),
	(Keybind::Numpad6, "key.keyboard.keypad.6", Some(77)),
	(Keybind::Numpad7, "key.keyboard.keypad.7", Some(71)),
	(Keybind::Numpad8, "key.keyboard.keypad.8", Some(72)),
	(Keybind::Numpad9, "key.keyboard.keypad.9", Some(73)),
	(Keybind::NumpadAdd, "key.keyboard.keypad.add", Some(78)),
	(
		Keybind::NumpadDecimal,
		"key.keyboard.keypad.decimal",
		Some(83),
	),
	(Keybind::NumpadEnter, "key.keyboard.keypad.enter", Some(156)),
	(Keybind::NumpadEqual, "key.keyboard.keypad.equal", Some(141)),
	(
		Keybind::NumpadMultiply,
		"key.keyboard.keypad.multiply",
		Some(55),
	),
	(
		Keybind::NumpadDivide,
		"key.keyboard.keypad.divide",
		Some(181),
	),
	(
		Keybind::NumpadSubtract,
		"key.keyboard.keypad.subtract",
		Some(74),
	),
	(Keybind::Down, "key.keyboard.down", Some(208)),
	(Keybind::Left, "key.keyboard.left", Some(203)),
	(Keybind::Right, "key.keyboard.right", Some(205)),
	(Keybind::Up, "key.keyboard.up", Some(200)),
	(Keybind::Apostrophe, "key.keyboard.apostrophe", Some(40)),
	(Keybind::Backslash, "key.keyboard.backslash", Some(43)),
	(Keybind::Comma, "key.keyboard.comma", Some(51)),
	(Keybind::Equal, "key.keyboard.equal", Some(13)),
	(Keybind::GraveAccent, "key.keyboard.grave.accent", Some(41)),
	(Keybind::LeftBracket, "key.keyboard.left.bracket", Some(26)),
	(
		Keybind::RightBracket,
		"key.keyboard.right.bracket",
		Some(27),
	),
	(Keybind::Minus, "key.keyboard.minus", Some(12)),
	(Keybind::Period, "key.keyboard.period", Some(52)),
	(Keybind::Semicolon, "key.keyboard.semicolon", Some(39)),
	(Keybind::Slash, "key.keyboard.slash", Some(53)),
	(Keybind::Space, "key.keyboard.space", Some(57)),
	(Keybind::Tab, "key.keyboard.tab", Some(15)),
	(Keybind::LeftAlt, "key.keyboard.left.alt", Some(56)),
	(Keybind::RightAlt, "key.keyboard.right.alt", Some(184)),
	(Keybind::LeftShift, "key.keyboard.left.shift", Some(42)),
	(Keybind::RightShift, "key.keyboard.right.shift", Some(54)),
	(Keybind::LeftControl, "key.keyboard.left.control", Some(29)),
	(
		Keybind::RightControl,
		"key.keyboard.right.control",
		Some(157),
	),
	(Keybind::LeftSystem, "key.keyboard.left.win", Some(219)),
	(Keybind::RightSystem, "key.keyboard.right.win", Some(220)),
	(Keybind::Enter, "key.keyboard.enter", Some(28)),
	(Keybind::Escape, "key.keyboard.escape", Some(1)),
	(Keybind::Backspace, "key.keyboard.backspace", Some(14)),
	(Keybind::Delete, "key.keyboard.delete", Some(211)),
	(Keybind::Home, "key.keyboard.home", Some(199)),
	(Keybind::End, "key.keyboard.end", Some(207)),
	(Keybind::Insert, "key.keyboard.insert", Some(210)),
	(Keybind::PageDown, "key.keyboard.page.down", Some(209)),
	(Keybind::PageUp, "key.keyboard.page.up", Some(201)),
	(Keybind::CapsLock, "key.keyboard.caps.lock", Some(58)),
	(Keybind::Pause, "key.keyboard.pause", Some(197)),
	(Keybind::ScrollLock, "key.keyboard.scroll.lock", Some(70)),
	(Keybind::Menu, "key.keyboard.menu", None),
	(Keybind::PrintScreen, "key.keyboard.print.screen", None),
	(Keybind::World1, "key.keyboard.world.1", None),
	(Keybind::World2, "key.keyboard.world.2", None),
];

/// Version-agnostic keybinds
#[derive(Deserialize, Serialize, Debug, Clone, PartialEq, Eq, Copy)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
#[allow(missing_docs)]
pub enum Keybind {
	Unbound,
	MouseLeft,
	MouseRight,
	MouseMiddle,
	Mouse4,
	Mouse5,
	Mouse6,
	Mouse7,
	Mouse8,
	Num0,
	Num1,
	Num2,
	Num3,
	Num4,
	Num5,
	Num6,
	Num7,
	Num8,
	Num9,
	A,
	B,
	C,
	D,
	E,
	F,
	G,
	H,
	I,
	J,
	K,
	L,
	M,
	N,
	O,
	P,
	Q,
	R,
	S,
	T,
	U,
	V,
	W,
	X,
	Y,
	Z,
	F1,
	F2,
	F3,
	F4,
	F5,
	F6,
	F7,
	F8,
	F9,
	F10,
	F11,
	F12,
	F13,
	F14,
	F15,
	F16,
	F17,
	F18,
	F19,
	F20,
	F21,
	F22,
	F23,
	F24,
	F25,
	NumLock,
	Numpad0,
	Numpad1,
	Numpad2,
	Numpad3,
	Numpad4,
	Numpad5,
	Numpad6,
	Numpad7,
	Numpad8,
	Numpad9,
	NumpadAdd,
	NumpadDecimal,
	NumpadEnter,
	NumpadEqual,
	NumpadMultiply,
	NumpadDivide,
	NumpadSubtract,
	Down,
	Left,
	Right,
	Up,
	Apostrophe,
	Backslash,
	Comma,
	Equal,
	GraveAccent,
	LeftBracket,
	RightBracket,
	Minus,
	Period,
	Semicolon,
	Slash,
	Space,
	Tab,
	LeftAlt,
	RightAlt,
	LeftShift,
	RightShift,
	LeftControl,
	RightControl,
	LeftSystem,
	RightSystem,
	Enter,
	Escape,
	Backspace,
	Delete,
	Home,
	End,
	Insert,
	PageDown,
	PageUp,
	CapsLock,
	Pause,
	ScrollLock,
	Menu,
	PrintScreen,
	World1,
	World2,
}

impl Display for Keybind {
	/// Convert to the keycode used after 1.13
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		let Some((_, keycode, _)) = KEYBIND_REGISTRY
			.iter()
			.find(|(keybind, _, _)| keybind == self)
		else {
			return Err(std::fmt::Error);
		};

		f.write_str(keycode)
	}
}

impl ToInt for Keybind {
	/// Convert to the keycode used before 1.13
	fn to_int(&self) -> i32 {
		KEYBIND_REGISTRY
			.iter()
			.find(|(keybind, _, _)| keybind == self)
			.and_then(|(_, _, keycode)| *keycode)
			.unwrap_or(0)
	}
}

impl Keybind {
	/// Parse a keybind from a legacy integer keycode.
	pub fn from_int(value: i32) -> Option<Self> {
		KEYBIND_REGISTRY
			.iter()
			.find(|(_, _, keycode)| *keycode == Some(value))
			.map(|(keybind, _, _)| *keybind)
	}

	/// Parse a keybind from a Minecraft key identifier.
	pub fn from_str(value: &str) -> Option<Self> {
		KEYBIND_REGISTRY
			.iter()
			.find(|(_, keycode, _)| *keycode == value)
			.map(|(keybind, _, _)| *keybind)
	}

	/// Returns either the key string or key code based on the minecraft version
	pub fn get_keycode(&self, before_1_13: bool) -> String {
		if before_1_13 {
			self.to_int().to_string()
		} else {
			self.to_string()
		}
	}

	/// Returns the keybind from either the key string or key code based on the minecraft version
	pub fn read_keycode(value: &str, before_1_13: bool) -> Option<Self> {
		if before_1_13 {
			let value = value.parse::<i32>().ok()?;
			Self::from_int(value)
		} else {
			Self::from_str(value)
		}
	}
}

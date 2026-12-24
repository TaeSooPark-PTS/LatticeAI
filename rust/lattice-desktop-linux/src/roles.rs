//! Accessibility of Linux in the words the rest of the application uses.

/// What an element said about itself. No role means that it did not answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Traits {
    pub role: Option<u32>,
    pub states: u64,
    pub actions: Vec<String>,
    /// Words for the role from the page that the element is part of.
    pub web_role: String,
    pub has_text: bool,
    pub takes_text: bool,
    pub has_number: bool,
}

pub const ACTIVE: u32 = 1;
pub const CHECKED: u32 = 4;
pub const EDITABLE: u32 = 7;
pub const ENABLED: u32 = 8;
pub const EXPANDABLE: u32 = 9;
pub const FOCUSED: u32 = 12;
pub const MULTI_LINE: u32 = 17;
pub const PRESSED: u32 = 20;
pub const SELECTED: u32 = 23;
pub const SENSITIVE: u32 = 24;
pub const SHOWING: u32 = 25;
pub const MANAGES_DESCENDANTS: u32 = 31;
pub const HAS_POPUP: u32 = 42;

const ALERT: u32 = 2;
const CHECK_BOX: u32 = 7;
const CHECK_MENU_ITEM: u32 = 8;
const COMBO_BOX: u32 = 11;
const DIALOG: u32 = 16;
const FILE_CHOOSER: u32 = 19;
const FRAME: u32 = 23;
const LABEL: u32 = 29;
const PAGE_TAB: u32 = 37;
const PASSWORD_TEXT: u32 = 40;
const RADIO_BUTTON: u32 = 44;
const RADIO_MENU_ITEM: u32 = 45;
const TEXT: u32 = 61;
const TOGGLE_BUTTON: u32 = 62;
const WINDOW: u32 = 69;
const AUTOCOMPLETE: u32 = 76;
const EDITBAR: u32 = 77;
const ENTRY: u32 = 79;
const DOCUMENT_FRAME: u32 = 82;
const DOCUMENTS: std::ops::RangeInclusive<u32> = 92..=96;

/// Name of a secret field, the same on every platform.
pub const SECURE_TEXT_FIELD: &str = "AXSecureTextField";
pub const PRESS: &str = "AXPress";
pub const SHOW_MENU: &str = "AXShowMenu";

/// What toolkits call the action of a click, the usual one first.
const PRESSING: [&str; 11] = [
    "click",
    "press",
    "activate",
    "toggle",
    "jump",
    "dodefault",
    "select",
    "check",
    "uncheck",
    "switch",
    "open",
];
const OPENING: [&str; 5] = [
    "menu",
    "showmenu",
    "show-menu",
    "showcontextmenu",
    "expand or contract",
];

fn position(names: &[String], known: &[&str]) -> Option<usize> {
    known.iter().find_map(|wanted| {
        names
            .iter()
            .position(|name| name.trim().eq_ignore_ascii_case(wanted))
    })
}

impl Traits {
    pub fn is(&self, state: u32) -> bool {
        self.states & (1 << state) != 0
    }

    /// Whether the content must not be read. An element that does not say what
    /// it is counts as a password field.
    pub fn is_secure(&self) -> bool {
        self.role.is_none_or(|role| role == PASSWORD_TEXT)
    }

    pub fn is_search(&self) -> bool {
        self.web_role
            .split_whitespace()
            .any(|word| matches!(word, "searchbox" | "search" | "combobox"))
            || matches!(self.role, Some(COMBO_BOX | AUTOCOMPLETE))
    }

    pub fn is_page(&self) -> bool {
        self.role
            .is_some_and(|role| role == DOCUMENT_FRAME || DOCUMENTS.contains(&role))
    }

    pub fn is_window(&self) -> bool {
        matches!(
            self.role,
            Some(ALERT | DIALOG | FILE_CHOOSER | FRAME | WINDOW)
        )
    }

    /// Whether the page that holds the element can name its role better.
    pub fn may_have_web_role(&self) -> bool {
        matches!(self.role, Some(ENTRY | TEXT | COMBO_BOX | AUTOCOMPLETE))
    }

    fn field(&self) -> &'static str {
        match (self.is(EDITABLE) || self.takes_text, self.is(MULTI_LINE)) {
            (_, true) => "AXTextArea",
            (true, false) if self.is_search() => "AXSearchField",
            (true, false) => "AXTextField",
            (false, false) => "AXStaticText",
        }
    }

    pub fn role(&self) -> &'static str {
        let Some(role) = self.role.filter(|_| !self.is_secure()) else {
            return SECURE_TEXT_FIELD;
        };
        match role {
            43 | 62 if self.is(HAS_POPUP) => "AXMenuButton",
            43 | 62 => "AXButton",
            129 => "AXMenuButton",
            CHECK_BOX => "AXCheckBox",
            RADIO_BUTTON => "AXRadioButton",
            PAGE_TAB => "AXTab",
            38 => "AXTabGroup",
            COMBO_BOX if self.is(EDITABLE) || self.takes_text => "AXComboBox",
            COMBO_BOX => "AXPopUpButton",
            ENTRY | TEXT | AUTOCOMPLETE | EDITBAR => self.field(),
            LABEL | 73 | 81 | 83 | 116 => "AXStaticText",
            88 => "AXLink",
            13 | 26 | 27 => "AXImage",
            31 | 98 => "AXList",
            32 | 90 | 91 => "AXRow",
            55 | 66 => "AXTable",
            56 => "AXCell",
            65 => "AXOutline",
            34 => "AXMenuBar",
            41 => "AXMenu",
            33 | 35 | CHECK_MENU_ITEM | RADIO_MENU_ITEM | 59 => "AXMenuItem",
            42 | 103 => "AXProgressIndicator",
            48 => "AXScrollBar",
            49 => "AXScrollArea",
            51 => "AXSlider",
            52 => "AXIncrementor",
            60 => "AXTextArea",
            63 => "AXToolbar",
            64 => "AXHelpTag",
            _ if self.is_window() => "AXWindow",
            _ if self.is_page() && self.is(EDITABLE) => "AXTextArea",
            _ if self.is_page() => "AXWebArea",
            _ => "AXGroup",
        }
    }

    /// Whether the element is on, for one that can be on or off.
    pub fn switched(&self) -> Option<bool> {
        match self.role? {
            CHECK_BOX | RADIO_BUTTON | CHECK_MENU_ITEM | RADIO_MENU_ITEM => Some(self.is(CHECKED)),
            TOGGLE_BUTTON => Some(self.is(PRESSED) || self.is(CHECKED)),
            PAGE_TAB => Some(self.is(SELECTED)),
            _ => None,
        }
    }

    /// The place of an action in the element's own list.
    pub fn index_of(&self, action: &str) -> Option<usize> {
        match action {
            PRESS => position(&self.actions, &PRESSING),
            SHOW_MENU => position(&self.actions, &OPENING),
            _ => None,
        }
    }

    pub fn offered(&self) -> Vec<String> {
        [PRESS, SHOW_MENU]
            .into_iter()
            .filter(|action| self.index_of(action).is_some())
            .map(str::to_string)
            .collect()
    }
}

/// Whether an input method turned Latin letters into others on their way.
/// `shown` is what stands before the caret after `typed` was typed.
pub fn was_turned(typed: &str, shown: &str) -> bool {
    let latin = |text: &str| text.chars().any(|c| c.is_ascii_alphabetic());
    latin(typed)
        && !latin(shown)
        && shown
            .chars()
            .any(|c| c.is_alphabetic() && !typed.contains(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(role: u32, states: &[u32]) -> Traits {
        Traits {
            role: Some(role),
            states: states.iter().fold(0, |all, state| all | 1 << state),
            ..Traits::default()
        }
    }

    #[test]
    fn a_password_field_and_a_silent_element_are_secret() {
        assert_eq!(of(PASSWORD_TEXT, &[EDITABLE]).role(), SECURE_TEXT_FIELD);
        assert_eq!(Traits::default().role(), SECURE_TEXT_FIELD);
        assert!(!of(ENTRY, &[]).is_secure());
    }

    #[test]
    fn a_field_is_named_by_what_it_takes() {
        assert_eq!(of(ENTRY, &[EDITABLE]).role(), "AXTextField");
        assert_eq!(of(TEXT, &[EDITABLE, MULTI_LINE]).role(), "AXTextArea");
        assert_eq!(of(TEXT, &[]).role(), "AXStaticText");
        let search = Traits {
            web_role: "searchbox".into(),
            ..of(ENTRY, &[EDITABLE])
        };
        assert_eq!(search.role(), "AXSearchField");
        assert_eq!(of(COMBO_BOX, &[]).role(), "AXPopUpButton");
        assert_eq!(of(43, &[HAS_POPUP]).role(), "AXMenuButton");
    }

    #[test]
    fn actions_are_found_by_the_names_that_toolkits_use() {
        let button = Traits {
            actions: vec!["Menu".into(), "press".into(), "Click".into()],
            ..of(43, &[])
        };
        assert_eq!(button.index_of(PRESS), Some(2));
        assert_eq!(button.offered(), [PRESS, SHOW_MENU]);
        assert!(of(43, &[]).offered().is_empty());
        assert_eq!(button.index_of("AXDelete"), None);
    }

    #[test]
    fn switches_say_whether_they_are_on() {
        assert_eq!(of(CHECK_BOX, &[CHECKED]).switched(), Some(true));
        assert_eq!(of(TOGGLE_BUTTON, &[]).switched(), Some(false));
        assert_eq!(of(LABEL, &[]).switched(), None);
    }

    #[test]
    fn letters_that_an_input_method_changed_are_noticed() {
        assert!(was_turned("hello", "ㅗ디ㅣㅐ"));
        assert!(!was_turned("hello", "say hello"));
        assert!(!was_turned("안녕", "안녕"));
        assert!(!was_turned("a안녕", "안녕"));
        assert!(!was_turned("hello", ""));
    }
}

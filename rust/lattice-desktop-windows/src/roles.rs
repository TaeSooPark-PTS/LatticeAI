//! UI Automation in the words the rest of the application uses.

/// What an element said about itself. `None` means that it did not answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Traits {
    pub control: i32,
    pub aria_role: String,
    pub password: Option<bool>,
    pub invokes: bool,
    pub toggles: bool,
    pub selects: bool,
    pub expands: bool,
    pub scrolls_into_view: bool,
    pub holds_value: bool,
}

pub const BUTTON: i32 = 50_000;
pub const COMBO_BOX: i32 = 50_003;
pub const EDIT: i32 = 50_004;
pub const DOCUMENT: i32 = 50_030;

/// Name of a secret field, the same on every platform.
pub const SECURE_TEXT_FIELD: &str = "AXSecureTextField";
pub const PRESS: &str = "AXPress";
pub const SHOW_MENU: &str = "AXShowMenu";
pub const SCROLL_TO_VISIBLE: &str = "AXScrollToVisible";

impl Traits {
    /// Whether the content must not be read. A field that takes text and does
    /// not say whether it is a password counts as one.
    pub fn is_secure(&self) -> bool {
        self.password
            .unwrap_or(matches!(self.control, EDIT | DOCUMENT | COMBO_BOX))
    }

    pub fn is_search(&self) -> bool {
        self.aria_role.eq_ignore_ascii_case("searchbox")
            || self.aria_role.eq_ignore_ascii_case("search")
    }

    pub fn role(&self) -> &'static str {
        if self.is_secure() {
            return SECURE_TEXT_FIELD;
        }
        match self.control {
            BUTTON => "AXButton",
            50_001 => "AXGroup",
            50_002 => "AXCheckBox",
            COMBO_BOX => "AXComboBox",
            EDIT if self.is_search() => "AXSearchField",
            EDIT => "AXTextField",
            50_005 => "AXLink",
            50_006 => "AXImage",
            50_007 | 50_024 | 50_029 => "AXRow",
            50_008 => "AXList",
            50_009 => "AXMenu",
            50_010 => "AXMenuBar",
            50_011 => "AXMenuItem",
            50_012 => "AXProgressIndicator",
            50_013 => "AXRadioButton",
            50_014 => "AXScrollBar",
            50_015 => "AXSlider",
            50_016 => "AXIncrementor",
            50_017 => "AXGroup",
            50_018 => "AXTabGroup",
            50_019 => "AXTab",
            50_020 => "AXStaticText",
            50_021 => "AXToolbar",
            50_022 => "AXHelpTag",
            50_023 => "AXOutline",
            50_028 => "AXTable",
            DOCUMENT if self.holds_value => "AXTextArea",
            DOCUMENT => "AXWebArea",
            50_031 if self.expands => "AXMenuButton",
            50_031 => "AXButton",
            50_032 => "AXWindow",
            _ => "AXGroup",
        }
    }

    pub fn actions(&self) -> Vec<String> {
        [
            (self.invokes || self.toggles || self.selects, PRESS),
            (self.expands, SHOW_MENU),
            (self.scrolls_into_view, SCROLL_TO_VISIBLE),
        ]
        .into_iter()
        .filter(|(offered, _)| *offered)
        .map(|(_, name)| name.to_string())
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(password: Option<bool>) -> Traits {
        Traits {
            control: EDIT,
            password,
            ..Traits::default()
        }
    }

    #[test]
    fn a_text_field_that_does_not_deny_being_secret_is_secret() {
        assert_eq!(edit(Some(true)).role(), SECURE_TEXT_FIELD);
        assert_eq!(edit(None).role(), SECURE_TEXT_FIELD);
        assert_eq!(edit(Some(false)).role(), "AXTextField");
        let button = Traits {
            control: BUTTON,
            ..Traits::default()
        };
        assert!(!button.is_secure());
    }

    #[test]
    fn a_page_is_no_text_field_and_a_search_field_says_so() {
        let mut page = Traits {
            control: DOCUMENT,
            password: Some(false),
            ..Traits::default()
        };
        assert_eq!(page.role(), "AXWebArea");
        page.holds_value = true;
        assert_eq!(page.role(), "AXTextArea");
        let search = Traits {
            aria_role: "SearchBox".into(),
            ..edit(Some(false))
        };
        assert_eq!(search.role(), "AXSearchField");
    }

    #[test]
    fn actions_follow_what_the_element_can_do() {
        let split = Traits {
            control: 50_031,
            password: Some(false),
            invokes: true,
            expands: true,
            ..Traits::default()
        };
        assert_eq!(split.actions(), [PRESS, SHOW_MENU]);
        assert_eq!(split.role(), "AXMenuButton");
        assert!(edit(Some(false)).actions().is_empty());
    }
}

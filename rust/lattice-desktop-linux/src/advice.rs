//! What the person can do about a missing part, in words they can follow.

use lattice_harness_api::actionable::{
    ActionCode, ActionableError, LocalizedText, RemediationAction,
};

/// A part of the desktop that is missing or refuses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Gap {
    NoDesktop,
    DesktopSilent,
    NoBus,
    NoPortal,
    NoPipewire,
    WholeMonitorOnly,
    NoInput,
    NoShortcuts,
    WatchOnly,
    NoControls,
    SomeControls,
    X11NoIsolation,
}

struct Words {
    key: &'static str,
    en: &'static str,
    ko: &'static str,
    steps: &'static [&'static str],
    ko_steps: &'static str,
    code: ActionCode,
    action: RemediationAction,
    retryable: bool,
}

fn words(gap: Gap) -> Words {
    use ActionCode as C;
    use RemediationAction as A;
    match gap {
        Gap::NoDesktop => Words {
            key: "desktop.linux.no_desktop",
            en: "No desktop is running, so there is no screen to read.",
            ko: "실행 중인 데스크톱이 없어 읽을 화면이 없습니다.",
            ko_steps: "데스크톱에 로그인한 뒤 그 안에서 Lattice AI를 시작하세요.",
            steps: &["Sign in to a desktop session and start Lattice AI from it."],
            code: C::BackendOffline,
            action: A::Retry,
            retryable: true,
        },
        Gap::DesktopSilent => Words {
            key: "desktop.linux.desktop_silent",
            en: "The desktop does not answer this program.",
            ko: "데스크톱이 이 프로그램에 응답하지 않습니다.",
            ko_steps: "로그인한 사용자로 Lattice AI를 시작하고, 그래도 응답이 없으면 다시 로그인하세요.",
            steps: &[
                "Start Lattice AI as the person who is signed in, not as another user.",
                "Sign out and in again if it still does not answer.",
            ],
            code: C::BackendOffline,
            action: A::Retry,
            retryable: true,
        },
        Gap::NoBus => Words {
            key: "desktop.linux.no_bus",
            en: "The message bus of the session cannot be reached.",
            ko: "세션의 메시지 버스에 연결할 수 없습니다.",
            ko_steps: "터미널 전용 세션이 아니라 데스크톱에서 Lattice AI를 시작하세요.",
            steps: &["Start Lattice AI from the desktop, not from a bare terminal session."],
            code: C::BackendOffline,
            action: A::Retry,
            retryable: true,
        },
        Gap::NoPortal => Words {
            key: "desktop.linux.no_portal",
            en: "The desktop offers no way to share a window.",
            ko: "이 데스크톱에는 창을 공유하는 기능이 없습니다.",
            ko_steps: "xdg-desktop-portal과 데스크톱에 맞는 구성 요소를 설치한 뒤 다시 로그인하세요.",
            steps: &[
                "Install xdg-desktop-portal and the part of it that belongs to your desktop.",
                "Sign out and in again.",
            ],
            code: C::BackendOffline,
            action: A::Retry,
            retryable: true,
        },
        Gap::NoPipewire => Words {
            key: "desktop.linux.no_pipewire",
            en: "PipeWire is not installed, so shared windows cannot be read.",
            ko: "PipeWire가 설치되어 있지 않아 공유한 창을 읽을 수 없습니다.",
            ko_steps: "PipeWire를 설치한 뒤 다시 로그인하세요.",
            steps: &["Install PipeWire, then sign out and in again."],
            code: C::BackendOffline,
            action: A::Retry,
            retryable: true,
        },
        Gap::WholeMonitorOnly => Words {
            key: "desktop.linux.whole_monitor_only",
            en: "The desktop shares only whole monitors, and Lattice AI reads single windows only.",
            ko: "이 데스크톱은 모니터 전체만 공유하는데, Lattice AI는 창 하나만 읽습니다.",
            ko_steps: "창 하나를 공유할 수 있는 버전으로 데스크톱 포털을 업데이트하세요.",
            steps: &[
                "Update the desktop portal of your desktop to a version that shares single windows.",
            ],
            code: C::PolicyDenied,
            action: A::ChangeRequest,
            retryable: false,
        },
        Gap::NoInput => Words {
            key: "desktop.linux.no_input",
            en: "The desktop's portal does not let programs send input, so Lattice AI only watches.",
            ko: "데스크톱 포털이 입력 전달을 지원하지 않아 Lattice AI는 보기만 합니다.",
            ko_steps: "원격 데스크톱 포털 2 이상이 있는 버전으로 데스크톱을 업데이트하세요.",
            steps: &["Update your desktop to a version with remote desktop portal 2 or newer."],
            code: C::PolicyDenied,
            action: A::ChangeRequest,
            retryable: false,
        },
        Gap::NoShortcuts => Words {
            key: "desktop.linux.no_shortcuts",
            en: "The desktop has no global shortcuts, so Lattice AI does not click at positions.",
            ko: "데스크톱에 전역 단축키 기능이 없어 Lattice AI가 화면 위치를 직접 클릭하지 않습니다.",
            ko_steps: "전역 단축키 포털이 있는 버전으로 업데이트하세요. 이름이 있는 버튼은 지금도 누를 수 있습니다. 한 번에 멈추려면 데스크톱 키보드 설정에서 ltcai stop 명령에 단축키를 지정하세요.",
            steps: &[
                "Update your desktop to a version whose portal has global shortcuts.",
                "Buttons that name themselves can still be pressed.",
                "To stop everything with a key, give the command ltcai stop a shortcut in the keyboard settings.",
            ],
            code: C::PolicyDenied,
            action: A::ChangeRequest,
            retryable: false,
        },
        Gap::WatchOnly => Words {
            key: "desktop.linux.watch_only",
            en: "This desktop gives no safe way to act, so Lattice AI only watches.",
            ko: "이 데스크톱에는 안전하게 조작할 방법이 없어 Lattice AI는 보기만 합니다.",
            ko_steps: "Lattice AI가 대신 조작하게 하려면 GNOME이나 KDE Plasma를 사용하세요.",
            steps: &["Use GNOME or KDE Plasma if you want Lattice AI to act for you."],
            code: C::PolicyDenied,
            action: A::ChangeRequest,
            retryable: false,
        },
        Gap::NoControls => Words {
            key: "desktop.linux.no_controls",
            en: "The accessibility service is missing, so buttons and fields cannot be read.",
            ko: "접근성 서비스가 없어 버튼과 입력란을 읽을 수 없습니다.",
            ko_steps: "at-spi2-core를 설치한 뒤 다시 로그인하세요.",
            steps: &["Install at-spi2-core, then sign out and in again."],
            code: C::TccPermissionDenied,
            action: A::OpenPermissionSettings,
            retryable: true,
        },
        Gap::SomeControls => Words {
            key: "desktop.linux.some_controls",
            en: "Accessibility is off, so some programs keep their buttons and fields to themselves.",
            ko: "접근성이 꺼져 있어 일부 프로그램의 버튼과 입력란이 보이지 않습니다.",
            ko_steps: "데스크톱 설정에서 접근성을 켜고, 읽을 프로그램을 다시 시작하세요.",
            steps: &[
                "Turn on accessibility in the settings of your desktop.",
                "Restart the program that you want Lattice AI to read.",
            ],
            code: C::TccPermissionDenied,
            action: A::OpenPermissionSettings,
            retryable: true,
        },
        Gap::X11NoIsolation => Words {
            key: "desktop.linux.x11_no_isolation",
            en: "X11 lets every program read and drive every other one, also without Lattice AI.",
            ko: "X11에서는 Lattice AI가 없어도 모든 프로그램이 서로의 화면을 읽고 조작할 수 있습니다.",
            ko_steps: "프로그램을 서로 분리하려면 로그인할 때 Wayland 세션을 고르세요.",
            steps: &["Choose the Wayland session when you sign in if you want programs kept apart."],
            code: C::PolicyDenied,
            action: A::ChangeRequest,
            retryable: false,
        },
    }
}

pub fn advise(gap: Gap) -> ActionableError {
    let words = words(gap);
    let mut advice = ActionableError::new(words.code).with_retryable(words.retryable);
    advice.message = words.en.to_string();
    advice.action = words.action;
    advice.remediation_steps = words.steps.iter().map(|step| step.to_string()).collect();
    advice.action_target = None;
    advice.with_explanation(LocalizedText {
        key: words.key.to_string(),
        en: format!("{} {}", words.en, words.steps.join(" ")),
        ko: format!("{} {}", words.ko, words.ko_steps),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Gap; 12] = [
        Gap::NoDesktop,
        Gap::DesktopSilent,
        Gap::NoBus,
        Gap::NoPortal,
        Gap::NoPipewire,
        Gap::WholeMonitorOnly,
        Gap::NoInput,
        Gap::NoShortcuts,
        Gap::WatchOnly,
        Gap::NoControls,
        Gap::SomeControls,
        Gap::X11NoIsolation,
    ];

    #[test]
    fn every_gap_says_what_to_do_in_both_languages() {
        let mut keys = std::collections::HashSet::new();
        for gap in ALL {
            let advice = advise(gap);
            let text = advice.explanation.expect("words");
            assert!(keys.insert(text.key));
            assert!(!text.ko.is_empty() && text.ko != text.en);
            assert!(!advice.remediation_steps.is_empty());
            assert_eq!(advice.action_target, None);
            let all = format!("{} {:?}", advice.message, advice.remediation_steps);
            assert!(!all.contains("macOS") && !all.contains("Ollama"), "{all}");
        }
    }
}

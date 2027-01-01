//! The words on the screen, in Korean and English.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    Korean,
    English,
}

impl Default for Language {
    fn default() -> Self {
        let set = ["LC_ALL", "LC_MESSAGES", "LANG"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.is_empty());
        match set {
            Some(locale) if !locale.starts_with("ko") => Self::English,
            _ => Self::Korean,
        }
    }
}

impl Language {
    /// The name that the host knows.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Korean => "ko",
            Self::English => "en",
        }
    }

    pub const fn other(self) -> Self {
        match self {
            Self::Korean => Self::English,
            Self::English => Self::Korean,
        }
    }
}

macro_rules! texts {
    ($($name:ident: $korean:literal, $english:literal;)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Text {
            $($name,)*
        }

        impl Text {
            pub const ALL: &'static [Self] = &[$(Self::$name,)*];

            pub const fn of(self, language: Language) -> &'static str {
                match (self, language) {
                    $((Self::$name, Language::Korean) => $korean,
                    (Self::$name, Language::English) => $english,)*
                }
            }
        }
    };
}

texts! {
    Brain: "브레인", "Brain";
    Capture: "담기", "Capture";
    Memory: "기억", "Memory";
    Chronicle: "연대기", "Chronicle";
    Review: "검토", "Review";
    Models: "모델", "Models";
    Settings: "설정", "Settings";
    Language: "English", "한국어";
    Send: "보내기", "Send";
    Placeholder: "메시지를 입력하세요. Enter로 보내고 Shift+Enter로 줄을 바꿉니다.",
        "Type a message. Enter sends it, Shift+Enter starts a new line.";
    Welcome: "무엇이든 물어보세요.", "Ask anything.";
    Stop: "멈추기", "Stop";
    Thinking: "생각하는 중…", "Thinking…";
    Interrupted: "답변이 도중에 끊겼습니다.", "The answer broke off.";
    Stopped: "여기서 멈췄습니다.", "Stopped here.";
    SignIn: "로그인이 필요합니다. 아직 이 앱에서는 로그인할 수 없으니 Web Studio를 이용해 주세요.",
        "You need to sign in. This app cannot do that yet, so please use Web Studio.";
    Broken: "Lattice가 알 수 없는 답을 보냈습니다.", "Lattice sent an answer that makes no sense.";
    PlanTitle: "이 작업을 진행할까요?", "Go ahead with this plan?";
    PlanApprove: "승인", "Approve";
    PlanDecline: "거절", "Decline";
    PlanSent: "진행하는 중…", "Working on it…";
    PlanApproved: "승인했습니다.", "Approved.";
    PlanDeclined: "거절했습니다.", "Declined.";
    PlanExpired: "승인할 수 있는 시간이 지났습니다. 다시 요청해 주세요.",
        "The time to approve is over. Please ask again.";
    Details: "자세히", "Details";
    Host: "호스트", "Host";
    HostChecking: "확인하는 중", "Checking";
    HostReady: "연결됨", "Connected";
    HostMissing: "이 컴퓨터에서 실행 중인 Lattice를 찾지 못했습니다.",
        "No Lattice host is running on this computer.";
    HostRefused: "Lattice가 이 앱의 연결을 거절했습니다.",
        "Lattice refused the connection of this app.";
    CheckAgain: "다시 확인", "Check again";
    Renderer: "그래픽", "Graphics";
    Microphone: "마이크", "Microphone";
    Shade: "밝기 전환", "Light or dark";
    Copy: "복사", "Copy";
    Copied: "복사했어요", "Copied";
    Talk: "말하기", "Talk";
    TalkEnd: "대화 끝내기", "End voice";
    TalkHold: "누르고 말하기", "Hold to talk";
    TalkHeld: "듣고 있어요", "Listening";
    TalkFree: "편하게 말씀하세요.", "Just talk.";
    TalkReady: "버튼을 누르고 있는 동안만 듣습니다.", "It listens only while you hold the button.";
    TalkGoOn: "계속하기", "Go on";
    TalkStopped: "말로 멈췄습니다.", "Stopped by voice.";
    VoiceStarting: "마이크를 준비하는 중…", "Getting the microphone ready…";
    VoiceOff: "꺼짐", "Off";
    VoiceModels: "이 언어를 알아듣는 음성 모델이 없습니다. Web Studio에서 설치해 주세요.",
        "No speech model for this language is installed. Please install one in Web Studio.";
    VoiceNoMicrophone: "마이크를 찾지 못했습니다.", "No microphone was found.";
    VoiceForbidden: "시스템 설정에서 마이크 사용을 허용해 주세요.",
        "Please allow the microphone in the system settings.";
    VoiceFailed: "음성 대화를 시작하지 못했습니다.", "The voice conversation could not start.";
    VoiceLost: "마이크 연결이 끊겼습니다.", "The microphone was disconnected.";
    VoiceDeafened: "비상 정지 상태라 듣지 않습니다.", "It does not listen while it is stopped.";
    VoiceHungUp: "음성 대화가 끊겼습니다.", "The voice conversation was cut off.";
    VoiceDead: "마이크에서 아무 소리도 들어오지 않습니다. 마이크 권한과 음소거를 확인해 주세요.",
        "The microphone is completely silent. Please check its permission and mute switch.";
    VoiceNotHeard: "방금 한 말을 알아듣지 못했습니다.", "That could not be understood.";
    VoiceNotSpoken: "답변을 소리 내어 읽지 못했습니다.", "The answer could not be read aloud.";
    HandsFree: "자유롭게 말하기", "Hands-free";
    OpenStudio: "Web Studio에서 열기", "Open in Web Studio";
    KeyTitle: "보안 키로 승인해야 합니다", "A security key must approve this";
    KeyBody: "보안 키 확인은 브라우저에서만 할 수 있습니다. Web Studio를 열어 이어서 승인하세요.",
        "Security keys work only in the browser. Open Web Studio to finish the approval.";
    StudioFailed: "브라우저를 열지 못했습니다.", "The browser could not be opened.";
    Cancel: "취소", "Cancel";
    Soon: "이 화면은 다음 단계에서 네이티브로 옮깁니다.",
        "This screen moves to the native app in a later step.";
    Screens: "화면", "Screens";
    Conversation: "대화", "Conversation";
    Composer: "메시지 입력", "Message";
    Graph: "지식 그래프", "Knowledge graph";
    LightIdle: "화면을 보거나 조작하거나 듣지 않습니다", "Not looking, acting or listening";
    LightControl: "앱을 조작하는 중", "Acting in an app";
    LightCapture: "화면을 보는 중", "Looking at the screen";
    LightListening: "듣는 중", "Listening";
    LightStopped: "멈춤: 보거나 조작하거나 들을 수 없습니다",
        "Stopped: it cannot look, act or listen";
    LightUnknown: "Lattice의 상태를 알 수 없습니다", "The state of Lattice is not known";
    TrayOpen: "Lattice 열기", "Open Lattice";
    TrayQuit: "종료", "Quit";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_is_there_in_both_languages() {
        for text in Text::ALL {
            let both = [Language::Korean, Language::English].map(|language| text.of(language));
            assert!(
                both.iter().all(|words| !words.trim().is_empty()),
                "{text:?}"
            );
            assert_ne!(both[0], both[1], "{text:?}");
        }
    }

    #[test]
    fn users_never_read_the_name_of_the_technique() {
        for text in Text::ALL {
            for language in [Language::Korean, Language::English] {
                let words = text.of(language).to_lowercase();
                for hidden in ["lora", "adapter", "어댑터"] {
                    assert!(!words.contains(hidden), "{text:?}");
                }
            }
        }
    }
}

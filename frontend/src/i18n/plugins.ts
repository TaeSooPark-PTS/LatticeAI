import { registerCopy } from "./registry";

registerCopy({
  ko: {
    "plugins.hint": "플러그인 화면은 앱과 분리된 영역에서 실행되며, 앱 기능은 허용된 요청만 사용할 수 있습니다.",
    "plugins.open": "{name} 열기",
    "plugins.slot": "{name} 플러그인 화면",
    "plugins.reload": "플러그인 다시 열기",
    "plugins.notice": "{name}: {message}",
    "plugins.status.connecting": "플러그인에 연결하는 중입니다.",
    "plugins.status.ready": "플러그인이 연결되었습니다.",
    "plugins.status.timeout": "플러그인이 응답하지 않아 화면을 닫았습니다.",
    "plugins.status.navigated": "플러그인이 다른 페이지로 이동해 연결을 끊었습니다.",
    "plugins.refused.id": "{name}: 플러그인 ID가 올바르지 않습니다.",
    "plugins.refused.disabled": "{name}: 설치하고 활성화해야 화면을 열 수 있습니다.",
    "plugins.refused.url": "{name}: 화면 주소가 분리된 플러그인 영역이 아닙니다.",
    "plugins.refused.size": "{name}: 화면 크기가 확인되지 않았거나 120KiB를 넘습니다.",
  },
  en: {
    "plugins.hint": "A plugin screen runs apart from the app and can only use the app through allowed requests.",
    "plugins.open": "Open {name}",
    "plugins.slot": "{name} plugin screen",
    "plugins.reload": "Open the plugin again",
    "plugins.notice": "{name}: {message}",
    "plugins.status.connecting": "Connecting to the plugin.",
    "plugins.status.ready": "The plugin is connected.",
    "plugins.status.timeout": "The plugin did not answer, so its screen was closed.",
    "plugins.status.navigated": "The plugin moved to another page, so it was disconnected.",
    "plugins.refused.id": "{name}: the plugin ID is not valid.",
    "plugins.refused.disabled": "{name}: install and enable the plugin to open its screen.",
    "plugins.refused.url": "{name}: the screen address is not in the separate plugin area.",
    "plugins.refused.size": "{name}: the screen size is unknown or above 120 KiB.",
  },
});

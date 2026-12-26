import { registerCopy } from "./registry";

registerCopy({
  ko: {
    "signing.unsupported": "보안 키 서명이 필요하지만 이 창에서는 보안 키를 쓸 수 없습니다. Chrome이나 Safari 같은 브라우저에서 http://localhost 주소로 열어 다시 시도하세요.",
    "signing.address": "보안 키 서명이 필요하지만 이 주소에서는 보안 키를 쓸 수 없습니다. http://localhost 주소로 열어 다시 시도하세요.",
    "signing.none": "보안 키 서명이 필요하지만 이 주소에 등록된 보안 키가 없습니다. 키를 등록한 주소로 열거나, 설정에서 복구 코드로 서명 요구를 끄세요.",
    "signing.cancelled": "보안 키가 서명하지 않아 실행하지 않았습니다.",
  },
  en: {
    "signing.unsupported": "This needs the signature of a security key, and this window cannot use one. Open the app in a browser such as Chrome or Safari at the http://localhost address and try again.",
    "signing.address": "This needs the signature of a security key, and keys do not work at this address. Open the app at the http://localhost address and try again.",
    "signing.none": "This needs the signature of a security key, and none is registered for this address. Open the address where you registered it, or turn signing off in Settings with your recovery code.",
    "signing.cancelled": "The security key did not sign, so nothing was done.",
  },
});

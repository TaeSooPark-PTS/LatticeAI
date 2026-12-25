export type SpokenCommand =
  | { do: "go"; target: string }
  | { do: "approve" | "decline"; nth: number | null }
  | { do: "summarize" }
  | { do: "back" | "down" | "up" | "waiting" | "help" | "end" };

const pages: Array<[target: string, korean: string, english: string]> = [
  ["/brain", "대화|채팅|홈|처음", "chat|home|brain"],
  ["/capture", "자료|파일", "sources|files"],
  ["/meetings", "회의록|회의", "meetings|meeting notes"],
  ["/memory", "기억", "memory|memories"],
  ["/chronicle", "연대기|기록", "chronicle|timeline"],
  ["/knowledge-graph", "그래프|지식그래프", "graph|knowledge graph"],
  ["/models", "ai모델|모델", "ai model|ai models|models"],
  ["/review", "작업|검토함|검토|승인목록|승인함", "work|review|review inbox"],
  ["/runs", "실행기록|실행", "runs"],
  ["/agents", "에이전트", "agents"],
  ["/activity", "활동|활동기록", "activity"],
  ["/settings", "설정", "settings"],
];
const firsts = ["첫번?째|1번째?|일번|하나", "두번?째|2번째?|이번째", "세번?째|3번째?|삼번", "네번?째|4번째?|사번", "다섯번?째|5번째?|오번"];
const ordinals = ["first|1st|one|1", "second|2nd|two|2", "third|3rd|three|3", "fourth|4th|four|4", "fifth|5th|five|5"];

const whole = (pattern: string) => new RegExp(`^(?:${pattern})$`);
const goKorean = pages.map(([target, name]) => [target, whole(`(?:${name})(?:페이지|화면|탭)?(?:으?로|을|를)?(?:가|가자|가줘|이동|이동해|이동해줘|열어|열어줘|보여|보여줘)?`)] as const);
const goEnglish = pages.map(([target, , name]) => [target, whole(`(?:go to |go |open |show |show me |switch to |take me to )?(?:the |my )?(?:${name})(?: page| screen| tab)?`)] as const);
const politeKorean = "(?:해|해줘|할게|합니다|하겠습니다)?";
const which = (korean: string) => whole(`(?:(${firsts.join("|")})(?:것|거|걸|건|항목)?(?:을|를|은)?)?(?:${korean})${politeKorean}`);
const whichEnglish = (english: string) => whole(`(?:${english})(?: it| this| that| the| number)*(?: (${ordinals.join("|")}))?(?: one| item)?`);
const answers = [
  ["approve", which("승인|허락"), whichEnglish("approve")],
  ["decline", which("거절|거부"), whichEnglish("decline|reject|deny")],
] as const;
const simple: Array<[SpokenCommand, RegExp, RegExp]> = [
  [{ do: "back" }, whole("뒤로|뒤로가|뒤로가줘|이전화면|이전화면으로"), whole("back|go back")],
  [{ do: "down" }, whole("아래로|내려|내려줘|아래로내려|아래로내려줘|스크롤내려|스크롤내려줘|더보여줘"), whole("down|scroll down|page down")],
  [{ do: "up" }, whole("위로|올려|올려줘|위로올려|위로올려줘|스크롤올려|스크롤올려줘"), whole("up|scroll up|page up")],
  [{ do: "summarize" }, whole("요약|요약해|요약해줘|요약해주세요"), whole("summarize|summarise|summary|summarize this|summarise this|sum it up")],
  [{ do: "waiting" }, whole("승인대기|대기목록|승인할거있어|승인할거뭐있어|뭐가기다려|기다리는거있어"), whole("what is waiting|what's waiting|whats waiting|waiting list")],
  [{ do: "help" }, whole("도움말|명령어|무슨말할수있어|뭐라고말해"), whole("help|commands|what can i say")],
  [{ do: "end" }, whole("음성꺼|음성꺼줘|음성끄기|음성대화꺼줘|그만들어"), whole("turn voice off|turn off voice|stop listening")],
];

function place(found: string | undefined, names: string[]): number | null {
  return found ? names.findIndex((name) => whole(name).test(found)) + 1 : null;
}

export function commandIn(text: string): SpokenCommand | null {
  const english = text.toLowerCase().replace(/[^\p{L}\p{N}' ]+/gu, " ").replace(/\s+/g, " ").trim().replace(/^please | please$/g, "");
  const korean = english.replace(/ /g, "").replace(/(?:주세요|줘요)$/, "줘").replace(/요$/, "");
  if (!korean) return null;
  for (const [command, inKorean, inEnglish] of simple) {
    if (inKorean.test(korean) || inEnglish.test(english)) return command;
  }
  for (const [kind, inKorean, inEnglish] of answers) {
    const spoken = inKorean.exec(korean);
    if (spoken) return { do: kind, nth: place(spoken[1], firsts) };
    const said = inEnglish.exec(english);
    if (said) return { do: kind, nth: place(said[1], ordinals) };
  }
  const page = [...goKorean.filter(([, pattern]) => pattern.test(korean)), ...goEnglish.filter(([, pattern]) => pattern.test(english))][0];
  return page ? { do: "go", target: page[0] } : null;
}

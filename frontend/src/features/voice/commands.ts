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
const goKorean = pages.map(([target, name]) => [target, whole(`(?:${name})(?:페이지|화면|탭)?(?:으?로|을|를)?(?:가|가자|가줘|이동|이동해|이동해줘|열어|열어줘|열었어|보여|보여줘)?`)] as const);
const goEnglish = pages.map(([target, , name]) => [target, whole(`(?:go to |go |open |show |show me |switch to |take me to )?(?:the |my )?(?:${name})(?: page| screen| tab)?`)] as const);
const politeKorean = "(?:해|해줘|할게|합니다|하겠습니다)?";
const which = (korean: string) => whole(`(?:(${firsts.join("|")})(?:것|거|걸|건|항목)?(?:을|를|은)?)?(?:${korean})${politeKorean}`);
const whichEnglish = (english: string) => whole(`(?:${english})(?: it| this| that| the| number)*(?: (${ordinals.join("|")}))?(?: one| item)?`);
const answers = [
  ["approve", which("승인|허락"), whichEnglish("approve")],
  ["decline", which("거절|거부"), whichEnglish("decline|reject|deny")],
] as const;
const simple: Array<[SpokenCommand, RegExp, RegExp]> = [
  [{ do: "back" }, whole("뒤로|뒤로가|뒤로가줘|뒤로갔어|이전화면|이전화면으로"), whole("back|go back")],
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

function sounds(text: string): string {
  return text.normalize("NFD");
}

function apart(one: string, other: string): number {
  let row = Array.from({ length: other.length }, (_, at) => at + 1);
  [...one].forEach((letter, line) => {
    let corner = line;
    let left = line + 1;
    row = row.map((above, at) => {
      left = Math.min(above + 1, left + 1, corner + (letter === other[at] ? 0 : 1));
      corner = above;
      return left;
    });
  });
  return row.reduce((_, last) => last, one.length);
}

const pageVerbs = ["열어", "열어줘", "보여", "보여줘", "이동해", "이동해줘", "가", "가줘"];
const pageEndings = ["", "을", "를", "로", "으로", "화면", "화면을", "화면으로", "페이지", "페이지를", "페이지로"];
const harmless: Array<[command: SpokenCommand, sound: string]> = [
  ...pages.flatMap(([target, names]) =>
    names.split("|").flatMap((name) =>
      pageEndings.flatMap((ending) => pageVerbs.map((verb): [SpokenCommand, string] => [{ do: "go", target }, sounds(name + ending + verb)])),
    ),
  ),
  ...["아래로내려줘", "스크롤내려줘"].map((said): [SpokenCommand, string] => [{ do: "down" }, sounds(said)]),
  ...["위로올려줘", "스크롤올려줘"].map((said): [SpokenCommand, string] => [{ do: "up" }, sounds(said)]),
  [{ do: "summarize" }, sounds("요약해줘")],
  [{ do: "waiting" }, sounds("승인할거있어")],
];

// WHY: a page opened by mistake does no harm, an approval does, so only what looks is guessed.
function nearly(korean: string): SpokenCommand | null {
  const heard = sounds(korean);
  const most = Math.min(2, Math.floor(heard.length / 10));
  let best = most + 1;
  let found = new Map<string, SpokenCommand>();
  for (const [command, sound] of harmless) {
    if (Math.abs(sound.length - heard.length) > most) continue;
    const far = apart(heard, sound);
    if (far > best || far > most) continue;
    if (far < best) found = new Map();
    best = far;
    found.set(JSON.stringify(command), command);
  }
  const [command, another] = found.values();
  return command && !another ? command : null;
}

const answerWords = ["승인", "승인해", "승인해줘", "허락해줘", "거절", "거절해", "거절해줘", "거부해줘", "approve", "approve it", "decline", "decline it", "reject", "reject it"].map(sounds);
const places = new RegExp(`^(?:${firsts.join("|")})(?:것|거|걸|건|항목)?(?:을|를|은)?`);

// WHY: what only sounds like an approval may ask the person to say it again, never approve.
export function mayBeAnswer(text: string): boolean {
  const heard = sounds(text.toLowerCase().replace(/[^\p{L}\p{N} ]+/gu, "").trim());
  const korean = sounds(text.replace(/[^\p{L}\p{N}]+/gu, "").replace(places, "").replace(/(?:주세요|줘요?)$/, "줘"));
  return answerWords.some((word) => Math.min(apart(heard, word), apart(korean, word)) <= Math.floor(word.length / 3));
}

export function commandIn(text: string): SpokenCommand | null {
  const english = text.toLowerCase().replace(/[^\p{L}\p{N}' ]+/gu, " ").replace(/\s+/g, " ").trim().replace(/^please | please$/g, "");
  const korean = english.replace(/ /g, "").replace(/(?:주세요|줘)(?:주세요|줘|세요|요)*$/, "줘").replace(/요+$/, "");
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
  return page ? { do: "go", target: page[0] } : nearly(korean);
}

import { existsSync, statSync } from "node:fs";
import path from "node:path";

const PICTURE = /\.(gif|jpe?g|png|svg|webp)$/i;

export function absoluteLinks(text, { repo, tag, file, root = "." }) {
  if (!/^[\w.-]+\/[\w.-]+$/.test(repo ?? "")) throw Error("Missing or invalid repository name");
  const resolve = link => {
    if (/^([a-z][a-z\d+.-]*:|\/\/|#)/i.test(link)) return link;
    const [, target, rest] = link.match(/^([^?#]*)(.*)$/);
    const place = path.posix.normalize(target.startsWith("/") ? target.slice(1) : path.posix.join(path.posix.dirname(file), target));
    const full = path.join(root, decodeURIComponent(place));
    if (place.startsWith("..") || !existsSync(full)) throw Error(`${file} links to ${link}, which does not exist`);
    const kind = PICTURE.test(place) ? "raw" : statSync(full).isDirectory() ? "tree" : "blob";
    return `https://github.com/${repo}/${kind}/${tag}/${place}${rest}`;
  };
  return text.split(/(^```[\s\S]*?^```[^\S\n]*$|`[^`\n]+`(?!\]))/m).map((part, index) => index % 2 ? part : part
    .replace(/(\]\(\s*<?)([^)\s>]+)/g, (_, start, link) => start + resolve(link))
    .replace(/^(\[[^\]\n]+\]:\s*<?)([^\s>]+)/gm, (_, start, link) => start + resolve(link))
    .replace(/(\b(?:src|href)=")([^"]+)/g, (_, start, link) => start + resolve(link))).join("");
}

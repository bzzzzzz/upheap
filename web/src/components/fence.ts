/** The fence's content: the block's text without its opening and closing fence lines. */
export function fenceContent(text: string): string {
  const lines = text.replace(/\n$/, "").split("\n");
  lines.shift();
  if (/^\s*(`{3,}|~{3,})\s*$/.test(lines.at(-1) ?? "")) lines.pop();
  return lines.join("\n");
}

/** The `<title>` of the HTML in an `html` fenced block's text, if it has a non-empty one. Parsing runs no script. */
export function htmlTitle(text: string): string | undefined {
  return new DOMParser().parseFromString(fenceContent(text), "text/html").title.trim() || undefined;
}

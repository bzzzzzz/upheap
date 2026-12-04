/** The fence's content: the block's text without its opening and closing fence lines. */
export function fenceContent(text: string): string {
  const lines = text.replace(/\n$/, "").split("\n");
  lines.shift();
  if (/^\s*(`{3,}|~{3,})\s*$/.test(lines.at(-1) ?? "")) lines.pop();
  return lines.join("\n");
}

import { useEffect, useId, useState } from "react";

import { Markdown } from "./Markdown";

let initialised: Promise<typeof import("mermaid").default> | undefined;

/** Loads mermaid in a chunk of its own, and sets it up once: strict, with no HTML in labels. */
function loadMermaid() {
  initialised ??= import("mermaid").then(({ default: mermaid }) => {
    mermaid.initialize({
      startOnLoad: false,
      securityLevel: "strict",
      htmlLabels: false,
      flowchart: { htmlLabels: false },
      theme: "neutral",
    });
    return mermaid;
  });
  return initialised;
}

/** The fence's content: the block's text without its opening and closing fence lines. */
function fenceContent(text: string): string {
  const lines = text.replace(/\n$/, "").split("\n");
  lines.shift();
  if (/^\s*(`{3,}|~{3,})\s*$/.test(lines.at(-1) ?? "")) lines.pop();
  return lines.join("\n");
}

/**
 * A `mermaid` fenced block, drawn as a diagram: the SVG goes into an `<img>` as a data URL, where nothing in it can
 * run, on a light panel so it reads in dark mode too. While it draws, and when it can't be drawn, the block shows as
 * the code block it is.
 */
export function MermaidDiagram({ text }: { text: string }) {
  const id = `mermaid-${useId().replace(/:/g, "")}`;
  const [drawn, setDrawn] = useState<{ text: string; svg: string }>();
  useEffect(() => {
    let current = true;
    loadMermaid()
      .then((mermaid) => mermaid.render(id, fenceContent(text)))
      .then(({ svg }) => {
        if (current) setDrawn({ text, svg });
      })
      .catch(() => {
        if (current) setDrawn(undefined);
        // A failed render may leave its error drawing in the page.
        document.getElementById(`d${id}`)?.remove();
      });
    return () => {
      current = false;
    };
  }, [id, text]);
  if (drawn?.text !== text) return <Markdown text={text} variant="document" />;
  return (
    <div className="overflow-x-auto rounded-lg bg-white p-3">
      <img
        alt="Diagram"
        src={"data:image/svg+xml," + encodeURIComponent(drawn.svg)}
        className="mx-auto h-auto max-w-full"
      />
    </div>
  );
}

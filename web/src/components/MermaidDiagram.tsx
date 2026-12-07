import { useEffect, useId, useState } from "react";

import { fenceContent } from "./fence";
import { Markdown } from "./Markdown";

let initialised: Promise<typeof import("mermaid").default> | undefined;

/**
 * Loads mermaid in a chunk of its own, and sets it up once: strict, with no HTML in labels.
 *
 * Mermaid draws a diagram in the app's own page before the SVG goes into the `<img>`, and anything that loads an
 * address while it's there makes every reader's browser fetch it. So a diagram's `%%{init}%%` or front matter can't
 * set the keys in `secure`: Mermaid's own, and those that would let it load one, HTML labels (an `<img>` in a label)
 * and the CSS ones (a `url()`). Mermaid drops a listed key at any depth, so `htmlLabels` covers `flowchart.htmlLabels`
 * too, and a diagram keeps its other flowchart and theme settings. An image shape (`A@{ img: "…" }`) isn't a setting:
 * the app's `img-src` policy stops it, and the blocked image fails the drawing.
 */
function loadMermaid() {
  initialised ??= import("mermaid").then(({ default: mermaid }) => {
    mermaid.initialize({
      startOnLoad: false,
      securityLevel: "strict",
      htmlLabels: false,
      flowchart: { htmlLabels: false },
      theme: "neutral",
      secure: [
        "secure",
        "securityLevel",
        "startOnLoad",
        "maxTextSize",
        "suppressErrorRendering",
        "maxEdges",
        "htmlLabels",
        "themeCSS",
        "fontFamily",
        "altFontFamily",
      ],
    });
    return mermaid;
  });
  return initialised;
}

/**
 * A `mermaid` fenced block, drawn as a diagram: the SVG goes into an `<img>` as a data URL, where nothing in it can
 * run or load, on a light panel so it reads in dark mode too. While it draws, and when it can't be drawn, the block
 * shows as the code block it is.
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

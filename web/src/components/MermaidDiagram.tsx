import { useEffect, useState } from "react";

import { fenceContent } from "./fence";
import { FRAME_SANDBOX } from "./HtmlFrame";
import { Markdown } from "./Markdown";

let renderer: { frame: HTMLIFrameElement; loaded: Promise<void> } | undefined;
let diagramsShown = 0;

/**
 * Draws a diagram in the frame Mermaid lives in, and returns its SVG. The frame is hidden, sandboxed to an opaque
 * origin and served with a policy of its own (crates/server/src/assets.rs), so a bug in Mermaid or its sanitizer can't
 * reach the reader's session, the API or this page. The text goes in a message with a port of its own to answer on:
 * all the frame can give back is an SVG string. One frame serves every diagram shown at once, so Mermaid loads once
 * per page, and it goes when the last of them does (`releaseRenderer`).
 */
async function renderMermaid(text: string): Promise<string> {
  if (!renderer) {
    const frame = document.createElement("iframe");
    frame.sandbox.value = FRAME_SANDBOX;
    // Hidden but laid out, since Mermaid measures text.
    frame.style.cssText = "position: fixed; top: 0; left: 0; width: 100vw; height: 0; border: 0; visibility: hidden";
    // A module script runs before `load`, so the frame listens by then.
    const loaded = new Promise<void>((resolve) => frame.addEventListener("load", () => resolve(), { once: true }));
    frame.src = `${import.meta.env.BASE_URL}mermaid-frame.html`;
    document.body.append(frame);
    renderer = { frame, loaded };
  }
  const { frame, loaded } = renderer;
  await loaded;
  const { port1, port2 } = new MessageChannel();
  const answer = new Promise<string>((resolve, reject) => {
    port1.onmessage = (event: MessageEvent<{ svg?: unknown }>) => {
      port1.close();
      if (typeof event.data.svg === "string") resolve(event.data.svg);
      else reject(new Error("The diagram couldn't be drawn"));
    };
  });
  frame.contentWindow?.postMessage(text, "*", [port2]);
  return answer;
}

/**
 * Removes the frame once no diagram is shown. A script running in it, through a bug in Mermaid, sees every diagram
 * sent to it and could send them out over WebRTC, which no policy stops; so it lives only as long as the diagrams of
 * one page, not the whole visit, where it would see the next document's, from any heap.
 */
function releaseRenderer() {
  diagramsShown -= 1;
  if (diagramsShown > 0) return;
  renderer?.frame.remove();
  renderer = undefined;
}

/**
 * A `mermaid` fenced block, drawn as a diagram: the SVG goes into an `<img>` as a data URL, where nothing in it can
 * run or load, on a light panel so it reads in dark mode too. While it draws, and when it can't be drawn, the block
 * shows as the code block it is.
 */
export function MermaidDiagram({ text }: { text: string }) {
  const [drawn, setDrawn] = useState<{ text: string; svg: string }>();
  useEffect(() => {
    diagramsShown += 1;
    return releaseRenderer;
  }, []);
  useEffect(() => {
    let current = true;
    renderMermaid(fenceContent(text))
      .then((svg) => {
        if (current) setDrawn({ text, svg });
      })
      .catch(() => {
        if (current) setDrawn(undefined);
      });
    return () => {
      current = false;
    };
  }, [text]);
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

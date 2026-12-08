import { useEffect, useState } from "react";

import { fenceContent } from "./fence";
import { FRAME_SANDBOX } from "./HtmlFrame";
import { Markdown } from "./Markdown";

let frame: HTMLIFrameElement | undefined;
let frameLoaded: Promise<void> | undefined;

/**
 * Draws a diagram in the frame Mermaid lives in, and returns its SVG. The frame is hidden, sandboxed to an opaque
 * origin and served with a policy of its own (crates/server/src/assets.rs), so a bug in Mermaid or its sanitizer can't
 * reach the reader's session, the API or this page. It is made once, for every diagram of the app, and the text goes in
 * a message with a port of its own to answer on: all the frame can give back is an SVG string.
 */
async function renderMermaid(text: string): Promise<string> {
  if (!frame) {
    const created = document.createElement("iframe");
    created.sandbox.value = FRAME_SANDBOX;
    // Hidden but laid out, since Mermaid measures text.
    created.style.cssText = "position: fixed; top: 0; left: 0; width: 100vw; height: 0; border: 0; visibility: hidden";
    // A module script runs before `load`, so the frame listens by then.
    frameLoaded = new Promise((resolve) => created.addEventListener("load", () => resolve(), { once: true }));
    created.src = `${import.meta.env.BASE_URL}mermaid-frame.html`;
    document.body.append(created);
    frame = created;
  }
  await frameLoaded;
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
 * A `mermaid` fenced block, drawn as a diagram: the SVG goes into an `<img>` as a data URL, where nothing in it can
 * run or load, on a light panel so it reads in dark mode too. While it draws, and when it can't be drawn, the block
 * shows as the code block it is.
 */
export function MermaidDiagram({ text }: { text: string }) {
  const [drawn, setDrawn] = useState<{ text: string; svg: string }>();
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

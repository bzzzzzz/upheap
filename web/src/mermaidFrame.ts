import mermaid from "mermaid";

// Mermaid draws here, in a sandboxed frame, and a diagram that names an address is stopped by this page's policy. Still
// a diagram's `%%{init}%%` or front matter can't set the keys in `secure`: Mermaid's own, and those that would turn
// on HTML labels (an `<img>` in a label) and the CSS ones (a `url()`). Mermaid drops a listed key at any depth, so
// `htmlLabels` covers `flowchart.htmlLabels` too, and a diagram keeps its other flowchart and theme settings. An image
// shape (`A@{ img: "…" }`) isn't a setting: the policy stops it, and the blocked image fails the drawing.
//
// Mermaid 12 gives most diagram types the ELK layout and the `neo` look by default. Diagrams keep the dagre layout and
// the classic look they were drawn with before, and a diagram can't switch either: a set value here wins over
// Mermaid's per-diagram defaults, and `look` and `layout` in `secure` keep a diagram's own settings out.
mermaid.initialize({
  startOnLoad: false,
  securityLevel: "strict",
  htmlLabels: false,
  flowchart: { htmlLabels: false },
  theme: "neutral",
  look: "classic",
  layout: "dagre",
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
    "look",
    "layout",
  ],
});

let drawings = 0;

// The app sends the text of a diagram with a port to answer on. Another frame of the page could send a message too, but
// all it can get back is an SVG on a port of its own.
addEventListener("message", (event: MessageEvent<string>) => {
  const port = event.ports[0];
  if (!port) return;
  mermaid.render(`mermaid-${drawings++}`, event.data).then(
    ({ svg }) => port.postMessage({ svg }),
    () => port.postMessage({}),
  );
});

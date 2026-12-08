import mermaid from "mermaid";

// Mermaid draws here, in a sandboxed frame, and a diagram that names an address is stopped by this page's policy. Still
// a diagram's `%%{init}%%` or front matter can't set the keys in `secure`: Mermaid's own, and those that would turn
// on HTML labels (an `<img>` in a label) and the CSS ones (a `url()`). Mermaid drops a listed key at any depth, so
// `htmlLabels` covers `flowchart.htmlLabels` too, and a diagram keeps its other flowchart and theme settings. An image
// shape (`A@{ img: "…" }`) isn't a setting: the policy stops it, and the blocked image fails the drawing.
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

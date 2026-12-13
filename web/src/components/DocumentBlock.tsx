import type { DocumentBlock } from "../api/schema";
import { ChartBlock } from "./ChartBlock";
import { HtmlFrame } from "./HtmlFrame";
import { Markdown } from "./Markdown";
import { MermaidDiagram } from "./MermaidDiagram";

/** A block: raw HTML as the text it is, a Mermaid diagram, a chart or an HTML block drawn, anything else as Markdown. */
export function Block({
  block,
  images,
  frames,
}: {
  block: DocumentBlock;
  images: (sha: string) => string;
  frames: (key: string) => { address: string; page: string; by: string };
}) {
  if (block.kind === "mermaid") return <MermaidDiagram text={block.text} />;
  if (block.kind === "chart") return <ChartBlock text={block.text} />;
  if (block.kind === "frame") return <HtmlFrame text={block.text} {...frames(block.key)} />;
  if (block.kind === "html") {
    return (
      <pre className="overflow-x-auto rounded-lg bg-sunken p-2 font-mono text-[13px] whitespace-pre-wrap">
        {block.text}
      </pre>
    );
  }
  return <Markdown text={block.text} variant="document" images={images} />;
}

import { FRAME_SANDBOX } from "../components/HtmlFrame";

/**
 * An HTML block alone, filling the window, for a mockup wider than the document's column (ux.md, Documents). Still in
 * a sandboxed frame, as on the document page: the block can't navigate this tab, which it could as a tab's own page.
 */
export function HtmlBlockPage({ address }: { address: string }) {
  return <iframe sandbox={FRAME_SANDBOX} src={address} title="HTML block" className="block h-dvh w-full bg-white" />;
}

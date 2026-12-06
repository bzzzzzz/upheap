import { Link } from "@tanstack/react-router";
import { ScrollText } from "lucide-react";

import type { HeapRef } from "../api/client";

/**
 * The heap's context, one click from its list (ux.md, The list): an icon link beside the heap name to the Context tab
 * of Settings, which everyone who sees the list can open. A link, so Back returns to the list.
 */
export function HeapContextLink({ heapRef, className }: { heapRef: HeapRef; className: string }) {
  return (
    <Link
      to="/teams/$team/heaps/$heap/settings/context"
      params={heapRef}
      aria-label="Heap context"
      title="Context"
      className={className}
    >
      <ScrollText aria-hidden="true" className="size-5" />
    </Link>
  );
}

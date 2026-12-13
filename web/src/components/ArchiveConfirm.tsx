import { useId } from "react";

import type { HeapSummary } from "../api/schema";
import { useMe } from "../api/queries/me";
import { MergeDialog } from "../pages/MergeConfirm";
import { treeOrder } from "./heapTree";
import { ProblemText } from "./ProblemText";

/**
 * The confirm before archiving a heap that has active heaps under it (ux.md, Heap settings): lists them as the tree
 * they sit in, and archives them all with it. `descendants` is what the archive was refused with; a heap whose parent
 * isn't listed is at the list's top, so the heaps directly under the one archived are.
 */
export function ArchiveConfirm({
  team,
  name,
  descendants,
  pending,
  error,
  onConfirm,
  onCancel,
}: {
  team: string;
  name: string;
  descendants: HeapSummary[];
  pending: boolean;
  error: Error | null;
  onConfirm: () => void;
  onCancel: () => void;
}) {
  const { data: me } = useMe();
  const bodyId = useId();
  const parents = new Map(me?.teams.find((t) => t.slug === team)?.heaps.map((h) => [h.id, h.parent_id]));
  const rows = treeOrder(descendants.map((heap) => ({ ...heap, parent_id: parents.get(heap.id) ?? null })));

  const body = (
    <div id={bodyId} className="flex min-w-0 flex-col gap-3 text-sm text-ink-soft">
      <ul aria-label="Heaps archived with it" className="max-h-[40dvh] overflow-y-auto">
        {rows.map(({ heap, depth }) => (
          <li
            key={heap.id}
            style={{ marginLeft: `${depth * 16}px` }}
            className="py-1.5 font-medium break-words text-ink"
          >
            {heap.name}
          </li>
        ))}
      </ul>
      <p>They become read-only with it. Unarchiving “{name}” brings them back.</p>
      <ProblemText error={error} className="text-overdue-ink" />
    </div>
  );

  return (
    <MergeDialog
      title={`Archive “${name}” and the heaps under it?`}
      body={body}
      bodyId={bodyId}
      actLabel={`Archive ${descendants.length + 1} heaps`}
      pending={pending}
      onConfirm={onConfirm}
      onCancel={onCancel}
    />
  );
}

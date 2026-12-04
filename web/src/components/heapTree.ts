/**
 * The heaps depth first, each child right after its parent and siblings in the order given, with how deep each sits. A
 * heap whose parent isn't among `heaps` is a root, so a heap under an archived one stays in view when archived heaps
 * are left out.
 */
export function treeOrder<H extends { id: string; parent_id: string | null }>(
  heaps: readonly H[],
): { heap: H; depth: number }[] {
  const ids = new Set(heaps.map((heap) => heap.id));
  const under = new Map<string, H[]>();
  for (const heap of heaps) {
    const parent = heap.parent_id !== null && ids.has(heap.parent_id) ? heap.parent_id : "";
    under.set(parent, [...(under.get(parent) ?? []), heap]);
  }
  const walk = (parent: string, depth: number): { heap: H; depth: number }[] =>
    (under.get(parent) ?? []).flatMap((heap) => [{ heap, depth }, ...walk(heap.id, depth + 1)]);
  return walk("", 0);
}

/** The ids of the heaps under `id` at any depth, not `id` itself. A repeated id is visited once, so a loop ends. */
export function heapsUnder(heaps: readonly { id: string; parent_id: string | null }[], id: string): Set<string> {
  const under = new Set<string>();
  const visit = (parent: string) => {
    for (const heap of heaps) {
      if (heap.parent_id === parent && heap.id !== id && !under.has(heap.id)) {
        under.add(heap.id);
        visit(heap.id);
      }
    }
  };
  visit(id);
  return under;
}

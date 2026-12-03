import { useQueryClient } from "@tanstack/react-query";
import { useState } from "react";

import { ApiProblem, requestIdOf } from "../api/client";
import type { Heap, HeapSummary, Me } from "../api/schema";
import { useSetHeapArchived } from "../api/queries/heaps";
import { meQuery } from "../api/queries/me";
import { meKey } from "../api/queries/keys";
import { ArchiveConfirm } from "./ArchiveConfirm";
import { problemMessage } from "./ProblemText";
import { useToast } from "./UndoToast";
import { listOf, plural } from "./words";

/**
 * The heaps under `id`, at any depth in `after`'s tree of the team `team`, that were archived in `before` and are
 * active in `after`, in `after`'s order: those that came back with it.
 */
function cameBack(before: Me | undefined, after: Me, team: string, id: string): string[] {
  const was = new Set(
    before?.teams
      .find((t) => t.slug === team)
      ?.heaps.filter((h) => h.archived)
      .map((h) => h.id),
  );
  const heaps = after.teams.find((t) => t.slug === team)?.heaps ?? [];
  const under = new Set([id]);
  for (let grew = true; grew;) {
    grew = false;
    for (const h of heaps) {
      if (!under.has(h.id) && h.parent_id !== null && under.has(h.parent_id)) {
        under.add(h.id);
        grew = true;
      }
    }
  }
  return heaps.filter((h) => !h.archived && h.id !== id && under.has(h.id) && was.has(h.id)).map((h) => h.name);
}

/** The archived heap `heap` sits under, if any: it can't be unarchived before that one is. */
export function archivedParent(me: Me | undefined, team: string, heap: Heap): HeapSummary | undefined {
  const parent = me?.teams.find((t) => t.slug === team)?.heaps.find((h) => h.id === heap.parent_id);
  return parent?.archived ? parent : undefined;
}

/**
 * Archives and unarchives heaps of the team `team`. Archiving offers Undo in the app's toast (ux.md, Rules §1). A heap
 * with active heaps under it is refused by the server; `confirm`, which the caller places in its JSX, then asks and
 * archives them with it. Unarchiving is its own way back and acts without Undo, but names the heaps that came back
 * with the heap. A failed archive or unarchive is left to `mutation.error`, shown where the button is; a failed Undo
 * goes in an error toast.
 */
export function useArchiveHeap(team: string) {
  const mutation = useSetHeapArchived(team);
  // The confirmed archive has its own mutation, so its error shows in the dialog and not under the button.
  const confirmed = useSetHeapArchived(team);
  const queryClient = useQueryClient();
  const setToast = useToast();
  const [refused, setRefused] = useState<{ heap: Heap; descendants: HeapSummary[] } | null>(null);

  const unarchive = (heap: Heap) => {
    const before = queryClient.getQueryData<Me>(meKey);
    mutation
      .mutateAsync({ heap, archived: false })
      // The mutation settles with `me` marked stale, so this fetches it, or takes it if that already did.
      .then(() => queryClient.fetchQuery(meQuery))
      .then((after) => {
        const names = cameBack(before, after, team, heap.id);
        if (names.length > 0) setToast({ message: `“${heap.name}” is unarchived, with ${listOf(names)}.` });
      })
      // The unarchive's error shows where the button is; a failed refetch only means no toast.
      .catch(() => undefined);
  };

  const archived = (done: Heap, message: string) =>
    setToast({
      message,
      undo: () =>
        // Undo uses the heap the server answered with, so a rename meanwhile doesn't leave it with a stale link name.
        mutation.mutateAsync({ heap: done, archived: false }).then(undefined, (error: Error) => {
          // Said once, in the toast: not again under the button the archive came from.
          mutation.reset();
          setToast({ message: problemMessage(error), error: true, requestId: requestIdOf(error) });
        }),
    });

  const archive = (heap: Heap) => {
    // `mutateAsync`, not `mutate` with callbacks: the toast can outlive the component that archived (it stays while
    // in the heap), and TanStack drops a call's callbacks once that component has unmounted.
    mutation.mutateAsync({ heap, archived: true }).then(
      (done) => archived(done, `“${heap.name}” is archived.`),
      (error: unknown) => {
        if (error instanceof ApiProblem && error.code === "heap_has_descendants" && error.descendants) {
          mutation.reset();
          setRefused({ heap, descendants: error.descendants });
        }
        // Other errors show under the button, from `mutation.error`.
      },
    );
  };

  const cancel = () => {
    confirmed.reset();
    setRefused(null);
  };
  const confirm = refused && (
    <ArchiveConfirm
      team={team}
      name={refused.heap.name}
      descendants={refused.descendants}
      pending={confirmed.isPending}
      error={confirmed.error}
      onCancel={cancel}
      onConfirm={() =>
        confirmed.mutateAsync({ heap: refused.heap, archived: true, withDescendants: true }).then(
          (done) => {
            setRefused(null);
            archived(
              done,
              `“${refused.heap.name}” and ${plural(refused.descendants.length, "heap")} under it are archived.`,
            );
          },
          // The error shows in the dialog, from `confirmed.error`.
          () => undefined,
        )
      }
    />
  );

  return { archive, unarchive, mutation, confirm: confirm || null };
}

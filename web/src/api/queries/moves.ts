import { hashKey, useMutation, useQueryClient } from "@tanstack/react-query";
import { api, unwrap, type HeapRef } from "../client";
import type { Item, ItemToStepRequest } from "../schema";
import {
  everyItemKey,
  everyRankedKey,
  distinctHeaps,
  closedKey,
  itemKey,
  acrossHeapsKey,
  acrossClosedKey,
  invalidateHeap,
  invalidateCounts,
  itemEditsScope,
} from "./keys";

/**
 * Closes the note `key` as became, once items were made from it. Its answer, the closed note, is written into the
 * cache, and the lists and open counts catch up.
 */
export function useBecame(heap: HeapRef) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (key: string) =>
      unwrap(
        await api.POST("/api/v1/teams/{team}/heaps/{heap}/items/{item}/became", {
          params: { path: { ...heap, item: key } },
        }),
      ),
    onSuccess: (saved) => queryClient.setQueryData(itemKey(heap, saved.key), saved),
    onSettled: () => invalidateHeap(queryClient, heap),
  });
}

/**
 * Moves an item to another heap, `to`, of any team the person is in. It runs in the item edits' scope and sends the
 * newest version it knows of, as `useUpdateItem` does. The saved item is written under its new heap's key (it may have a new key there),
 * and both heaps and the open counts are fetched again, whatever the outcome. Nothing waits for those fetches, so the
 * app can go to the item's new address at once; after a move the old address isn't fetched again, as its pane is
 * still open until then and would say the item doesn't exist.
 */
export function useMoveItem(heap: HeapRef) {
  const queryClient = useQueryClient();
  return useMutation({
    scope: itemEditsScope,
    mutationFn: async ({ item, to }: { item: Item; to: HeapRef & { id: string } }) => {
      const version = Math.max(item.version, queryClient.getQueryData<Item>(itemKey(heap, item.key))?.version ?? 0);
      return unwrap(
        await api.POST("/api/v1/teams/{team}/heaps/{heap}/items/{item}/move", {
          params: { path: { ...heap, item: item.key }, header: { "If-Match": `"${version}"` } },
          body: { heap_id: to.id },
        }),
      );
    },
    onSuccess: (saved, { to }) => queryClient.setQueryData(itemKey(to, saved.key), saved),
    onSettled: (saved, _error, { item, to }) => {
      const gone = hashKey(itemKey(heap, item.key));
      // Every list, as a parent heap's list can hold the items of both heaps.
      for (const queryKey of [everyRankedKey, closedKey(heap), closedKey(to)]) {
        void queryClient.invalidateQueries({ queryKey });
      }
      void queryClient.invalidateQueries({ queryKey: acrossHeapsKey });
      void queryClient.invalidateQueries({ queryKey: acrossClosedKey });
      void queryClient.invalidateQueries({
        queryKey: everyItemKey,
        predicate: (query) => saved === undefined || query.queryHash !== gone,
      });
      void invalidateCounts(queryClient);
    },
  });
}

/**
 * Moves several items of one team, each from its own heap `heapOf(item)`, to another heap of the team, `to`, in one
 * request. Each carries the newest version known, as `useMoveItem` sends it, and moves on its own: the answer lists the
 * items that moved and those that didn't, with the problem for each. Nothing navigates, as the list stays where it is.
 */
export function useMoveItems(team: string) {
  const queryClient = useQueryClient();
  return useMutation({
    scope: itemEditsScope,
    mutationFn: async ({
      items,
      to,
      heapOf,
    }: {
      items: Item[];
      to: HeapRef & { id: string };
      heapOf: (item: Item) => HeapRef;
    }) =>
      unwrap(
        await api.POST("/api/v1/teams/{team}/items/move", {
          params: { path: { team } },
          body: {
            heap_id: to.id,
            items: items.map((item) => ({
              id: item.id,
              version: Math.max(
                item.version,
                queryClient.getQueryData<Item>(itemKey(heapOf(item), item.key))?.version ?? 0,
              ),
            })),
          },
        }),
      ),
    onSettled: (_response, _error, { items, to, heapOf }) => {
      // Every list, as a parent heap's list can hold the items of the heaps under it.
      void queryClient.invalidateQueries({ queryKey: everyRankedKey });
      for (const heap of distinctHeaps([...items.map(heapOf), to])) {
        void queryClient.invalidateQueries({ queryKey: closedKey(heap) });
      }
      void queryClient.invalidateQueries({ queryKey: acrossHeapsKey });
      void queryClient.invalidateQueries({ queryKey: acrossClosedKey });
      void queryClient.invalidateQueries({ queryKey: everyItemKey });
      void invalidateCounts(queryClient);
    },
  });
}

/**
 * Makes the note `key` a step of an open task of the same heap. The server closes the note as became; its answer is
 * written into the cache. Settling waits for the lists and items to be fetched again, so a caller reading the cache
 * after a refusal sees what the server has now.
 */
export function useNoteToStep(heap: HeapRef) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({ key, body }: { key: string; body: ItemToStepRequest }) =>
      unwrap(
        await api.POST("/api/v1/teams/{team}/heaps/{heap}/items/{item}/to-step", {
          params: { path: { ...heap, item: key } },
          body,
        }),
      ),
    onSuccess: (saved) => queryClient.setQueryData(itemKey(heap, saved.key), saved),
    onSettled: () => invalidateHeap(queryClient, heap),
  });
}

import { useMutation, useQueryClient } from "@tanstack/react-query";
import { api, ApiProblem, unwrap, type HeapRef } from "../client";
import type { Item, SendToAgentRequest } from "../schema";
import {
  agentHeapsKey,
  everyRankedKey,
  itemKey,
  acrossHeapsKey,
  invalidateCounts,
  replaceListedItem,
  dropStuckRow,
  writeSavedItem,
} from "./keys";

/**
 * Sends the item, of `heap`, to an agent. The answer is the whole item, with its turn, and replaces the cached one and
 * the lists' copies; sending needs no version, as a turn is its own row. A send refused because someone else sent the
 * item first, or blocked it, fetches it again; so does one refused because someone else changed the item since the
 * `changed_at` it carries (the body's, from the item the sender read), so the page shows the change.
 */
export function useSendToAgent() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({ heap, item, body }: { heap: HeapRef; item: Item; body: SendToAgentRequest }) =>
      unwrap(
        await api.POST("/api/v1/teams/{team}/heaps/{heap}/items/{item}/turn", {
          params: { path: { ...heap, item: item.key } },
          body,
        }),
      ),
    onSuccess: async (saved, { heap }) => {
      await writeSavedItem(queryClient, heap, saved);
      replaceListedItem(queryClient, saved);
    },
    onError: (error, { heap, item }) => {
      if (!(error instanceof ApiProblem)) return;
      // Returned for a change, so the form stays pending until the item has been fetched again and a second send
      // doesn't go with the old `changed_at`.
      if (error.code === "item_changed") return queryClient.invalidateQueries({ queryKey: itemKey(heap, item.key) });
      // Someone else's send got there first, or their agent holds the item now: the item shows it.
      if (error.code === "turn_open" || error.code === "item_held") {
        void queryClient.invalidateQueries({ queryKey: itemKey(heap, item.key) });
      }
    },
    // Not returned: the mutation is done once the server has the turn, and the lists catch up after. The lists say
    // which items an agent has, and a turn moves an item's allowed actions.
    onSettled: (_saved, _error, { body }) => {
      void queryClient.invalidateQueries({ queryKey: everyRankedKey });
      void queryClient.invalidateQueries({ queryKey: acrossHeapsKey });
      void invalidateCounts(queryClient);
      // A send that adds the heap changes the agent's heaps.
      if (body.accept_heap) void queryClient.invalidateQueries({ queryKey: agentHeapsKey });
    },
  });
}

/**
 * Takes the item back from the agent. Taking back what no agent has is not an error: the item comes back as it is. A
 * stuck item's row leaves Waiting for me at once; the refetch below confirms it, and the questions the agent asked.
 */
export function useTakeBack(heap: HeapRef) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (item: Pick<Item, "key">) =>
      unwrap(
        await api.DELETE("/api/v1/teams/{team}/heaps/{heap}/items/{item}/turn", {
          params: { path: { ...heap, item: item.key } },
        }),
      ),
    onSuccess: async (saved) => {
      await writeSavedItem(queryClient, heap, saved);
      replaceListedItem(queryClient, saved);
      dropStuckRow(queryClient, saved.id);
    },
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: everyRankedKey });
      void queryClient.invalidateQueries({ queryKey: acrossHeapsKey });
      void invalidateCounts(queryClient);
    },
  });
}

/**
 * Lets the agents try again at an item whose turn is stuck. The answer is the whole item, which replaces the cached one,
 * and its row leaves Waiting for me at once. A retry of a turn that is no longer stuck (someone took it back or retried
 * it first) fetches the item and the lists again.
 */
export function useRetryTurn(heap: HeapRef) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (item: Pick<Item, "key">) =>
      unwrap(
        await api.POST("/api/v1/teams/{team}/heaps/{heap}/items/{item}/turn/retry", {
          params: { path: { ...heap, item: item.key } },
        }),
      ),
    onSuccess: async (saved) => {
      await writeSavedItem(queryClient, heap, saved);
      replaceListedItem(queryClient, saved);
      dropStuckRow(queryClient, saved.id);
    },
    onError: (_error, item) => {
      void queryClient.invalidateQueries({ queryKey: itemKey(heap, item.key) });
    },
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: everyRankedKey });
      void queryClient.invalidateQueries({ queryKey: acrossHeapsKey });
      void invalidateCounts(queryClient);
    },
  });
}

/**
 * Sends back the work an agent brought to a stable state short of done, with a line saying what is wrong. The answer is
 * the whole item, with its new turn, which replaces the cached one and the lists' copies. Nothing left to send back
 * (someone else sent the item on first) fetches the item again, as does a request refused because someone else changed
 * the item since `changed_at`, the item's as the sender read it.
 */
export function useRedoTurn(heap: HeapRef) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({
      item,
      line,
      changed_at,
    }: {
      item: Pick<Item, "key">;
      line: string;
      changed_at: Item["changed_at"];
    }) =>
      unwrap(
        await api.POST("/api/v1/teams/{team}/heaps/{heap}/items/{item}/turn/redo", {
          params: { path: { ...heap, item: item.key } },
          body: { line, changed_at },
        }),
      ),
    onSuccess: async (saved) => {
      await writeSavedItem(queryClient, heap, saved);
      replaceListedItem(queryClient, saved);
    },
    // Returned, so the caller's error handler runs once the item has been fetched again.
    onError: (error, { item }) => {
      if (error instanceof ApiProblem && (error.code === "nothing_to_redo" || error.code === "item_changed")) {
        return queryClient.invalidateQueries({ queryKey: itemKey(heap, item.key) });
      }
    },
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: everyRankedKey });
      void queryClient.invalidateQueries({ queryKey: acrossHeapsKey });
      void invalidateCounts(queryClient);
    },
  });
}

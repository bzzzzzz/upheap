import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { api, unwrap, type HeapRef } from "../client";
import type { AgentHeapChange, AgentHeaps } from "../schema";
import { acrossHeapsKey, agentHeapsKey, everyRankedKey, invalidateCounts } from "./keys";

/** The heaps the person's agent takes work from, each with how many open turns the person has in it. */
export const useAgentHeaps = () =>
  useQuery({
    queryKey: agentHeapsKey,
    queryFn: async () => unwrap(await api.GET("/api/v1/me/agent-heaps")),
  });

/** Puts the heap in the person's agent heaps. The answer holds the whole set, which replaces the cached one. */
export function useAddAgentHeap() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (heap: HeapRef) =>
      unwrap(await api.PUT("/api/v1/teams/{team}/heaps/{heap}/agent", { params: { path: heap } })),
    onSuccess: ({ heaps }) => queryClient.setQueryData<AgentHeaps>(agentHeapsKey, { heaps }),
  });
}

/**
 * Takes the heap out of the person's agent heaps. Without `takeBack` a heap where the agent holds items is not taken
 * out: the answer says what would be (`changed` false, with `taken_back` or `finishing`). With it the turns are taken
 * back, which changes the lists, so they are fetched again. The answer's set replaces the cached one.
 */
export function useRemoveAgentHeap() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({ heap, takeBack }: { heap: HeapRef; takeBack: boolean }): Promise<AgentHeapChange> =>
      unwrap(
        await api.DELETE("/api/v1/teams/{team}/heaps/{heap}/agent", {
          params: { path: heap, query: takeBack ? { take_back: true } : {} },
        }),
      ),
    onSuccess: ({ heaps }) => queryClient.setQueryData<AgentHeaps>(agentHeapsKey, { heaps }),
    onSettled: (_answer, _error, { takeBack }) => {
      if (!takeBack) return;
      void queryClient.invalidateQueries({ queryKey: everyRankedKey });
      void queryClient.invalidateQueries({ queryKey: acrossHeapsKey });
      void invalidateCounts(queryClient);
    },
  });
}

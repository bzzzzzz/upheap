import { useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { api, unwrap, type HeapRef } from "../client";
import type { AgentHeap, AgentHeapChange, AgentHeaps, Agents } from "../schema";
import { acrossHeapsKey, agentHeapsKey, agentsKey, everyRankedKey, invalidateCounts } from "./keys";

/**
 * The default set: the heaps agents without heaps of their own take work from, each with how many open turns the
 * person has in it.
 */
export const useAgentHeaps = () =>
  useQuery({
    queryKey: agentHeapsKey,
    queryFn: async () => unwrap(await api.GET("/api/v1/me/agent-heaps")),
  });

/** The person's agents, by name, each with its own heaps. An agent is made by a claim that names it. */
export const useAgents = () =>
  useQuery({
    queryKey: agentsKey,
    queryFn: async () => unwrap(await api.GET("/api/v1/me/agents")),
  });

/**
 * Writes the answer's set into the cache: the default set when no agent is named, else that agent's own heaps, matched
 * by name.
 */
function setHeaps(queryClient: QueryClient, agent: string | undefined, heaps: AgentHeap[]) {
  if (agent === undefined) {
    queryClient.setQueryData<AgentHeaps>(agentHeapsKey, { heaps });
    return;
  }
  queryClient.setQueryData<Agents>(
    agentsKey,
    (cached) => cached && { agents: cached.agents.map((each) => (each.name === agent ? { ...each, heaps } : each)) },
  );
}

/** What taking back turns changes: the lists, so they are fetched again. */
function invalidateLists(queryClient: QueryClient) {
  void queryClient.invalidateQueries({ queryKey: everyRankedKey });
  void queryClient.invalidateQueries({ queryKey: acrossHeapsKey });
  void invalidateCounts(queryClient);
}

/**
 * Puts the heap in the default set, or with `agent` in that agent's own heaps. The answer holds the whole set, which
 * replaces the cached one.
 */
export function useAddAgentHeap() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({ heap, agent }: { heap: HeapRef; agent?: string | undefined }) =>
      unwrap(
        await api.PUT("/api/v1/teams/{team}/heaps/{heap}/agent", {
          params: { path: heap, query: agent === undefined ? {} : { agent } },
        }),
      ),
    onSuccess: ({ heaps }, { agent }) => setHeaps(queryClient, agent, heaps),
  });
}

/**
 * Takes the heap out of the default set, or with `agent` out of that agent's own heaps. Without `takeBack` a heap
 * where agents hold items is not taken out: the answer says what would be (`changed` false, with `taken_back` or
 * `finishing`). With it the turns are taken back, which changes the lists, so they are fetched again. The answer's set
 * replaces the cached one.
 */
export function useRemoveAgentHeap() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({
      heap,
      agent,
      takeBack,
    }: {
      heap: HeapRef;
      agent?: string | undefined;
      takeBack: boolean;
    }): Promise<AgentHeapChange> =>
      unwrap(
        await api.DELETE("/api/v1/teams/{team}/heaps/{heap}/agent", {
          params: {
            path: heap,
            query: { ...(agent !== undefined && { agent }), ...(takeBack && { take_back: true }) },
          },
        }),
      ),
    onSuccess: ({ heaps }, { agent }) => setHeaps(queryClient, agent, heaps),
    onSettled: (_answer, _error, { takeBack }) => {
      if (takeBack) invalidateLists(queryClient);
    },
  });
}

/**
 * Removes the agent and its own heaps. Without `takeBack` an agent that holds items is not removed: the answer says
 * what would be taken back (`changed` false). With it the turns are taken back, so the lists are fetched again.
 */
export function useRemoveAgent() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({ agent, takeBack }: { agent: string; takeBack: boolean }): Promise<AgentHeapChange> =>
      unwrap(
        await api.DELETE("/api/v1/me/agents/{agent}", {
          params: { path: { agent }, query: takeBack ? { take_back: true } : {} },
        }),
      ),
    // Drops the agent from the cache at once, so the caller moves focus once the page has dropped it (the Default heaps'
    // heading is made anew when the last agent goes), and a failed refetch can't leave it listed.
    onSuccess: ({ changed }, { agent, takeBack }) => {
      if (!changed) return;
      queryClient.setQueryData<Agents>(
        agentsKey,
        (cached) => cached && { agents: cached.agents.filter((each) => each.name !== agent) },
      );
      if (takeBack) invalidateLists(queryClient);
    },
  });
}

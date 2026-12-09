import { keepPreviousData, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { api, ensureOk, unwrap } from "../client";
import type { DataDays, Role, Team, TeamAddBlock } from "../schema";
import {
  apiKey,
  rankedKey,
  closedKey,
  tagsKey,
  parametersKey,
  teamKey,
  teamKeys,
  heapRecordKeys,
  invalidateMe,
  invalidateTeam,
} from "./keys";

/** The team whose slug is `team`. */
export function useTeam(team: string) {
  return useQuery({
    queryKey: teamKey(team),
    queryFn: async () => unwrap(await api.GET("/api/v1/teams/{team}", { params: { path: { team } } })),
  });
}

/**
 * What happened in the team's heaps over the last `days` days, or in its heap `heap` alone (ux.md, Data). Fetched on
 * open, on focus and on each change of choice, not polled; the figures stay on screen while another choice loads.
 */
export function useTeamData(team: string, choice: { heap: string | undefined; days: DataDays }) {
  return useQuery({
    queryKey: apiKey("/api/v1/teams/{team}/data", {
      path: { team },
      query: { heap: choice.heap, days: choice.days },
    }),
    queryFn: async () =>
      unwrap(
        await api.GET("/api/v1/teams/{team}/data", {
          params: { path: { team }, query: { heap: choice.heap, days: choice.days } },
        }),
      ),
    placeholderData: keepPreviousData,
  });
}

/** Starts a team. Without a `slug`, the server makes one from the name. */
export function useCreateTeam() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (body: { name: string; slug?: string }) => unwrap(await api.POST("/api/v1/teams", { body })),
    onSuccess: (team) => queryClient.setQueryData(teamKey(team.slug), team),
    onSettled: () => invalidateMe(queryClient),
  });
}

/**
 * Renames the team or gives it a new slug. A new slug is a new path, so the app moves there before the old one is
 * refetched into a "not found".
 */
export function useUpdateTeam() {
  const queryClient = useQueryClient();
  const navigate = useNavigate();
  return useMutation({
    mutationFn: async ({ team, patch }: { team: Team; patch: { name?: string; slug?: string } }) =>
      unwrap(
        await api.PATCH("/api/v1/teams/{team}", {
          params: { path: { team: team.slug }, header: { "If-Match": `"${team.version}"` } },
          body: patch,
        }),
      ),
    onSuccess: async (saved, { team }) => {
      queryClient.setQueryData(teamKey(saved.slug), saved);
      if (saved.slug !== team.slug) {
        await navigate({ to: "/teams/$team", params: { team: saved.slug }, replace: true });
      }
    },
    onSettled: (saved, _error, { team }) => invalidateTeam(queryClient, saved?.slug ?? team.slug),
  });
}

export function useAddMember(team: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (userId: string) =>
      unwrap(await api.POST("/api/v1/teams/{team}/members", { params: { path: { team } }, body: { user_id: userId } })),
    onSettled: () => invalidateTeam(queryClient, team),
  });
}

export function useSetMemberRole(team: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({ username, role }: { username: string; role: Role }) =>
      unwrap(
        await api.PATCH("/api/v1/teams/{team}/members/{username}", {
          params: { path: { team, username } },
          body: { role },
        }),
      ),
    onSettled: () => invalidateTeam(queryClient, team),
  });
}

export function useRemoveMember(team: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (username: string) =>
      ensureOk(await api.DELETE("/api/v1/teams/{team}/members/{username}", { params: { path: { team, username } } })),
    onSettled: () => invalidateTeam(queryClient, team),
  });
}

/**
 * Leaves the team, then goes to the Teams view. The team and its heaps are out of reach afterwards, so their cache
 * entries are dropped, after navigating away: dropping them while the team page still shows would refetch them into
 * a "not found".
 */
export function useLeaveTeam(team: Team) {
  const queryClient = useQueryClient();
  const navigate = useNavigate();
  return useMutation({
    // With no body unless the team is to be blocked from adding the user again.
    mutationFn: async (blockAdds: boolean) =>
      ensureOk(
        await api.POST("/api/v1/teams/{team}/leave", {
          params: { path: { team: team.slug } },
          ...(blockAdds && { body: { block_adds: true } }),
        }),
      ),
    onSuccess: async (_, blockAdds) => {
      // In place of the team's page, so Back doesn't lead to a team the user is no longer in.
      await navigate({ to: "/teams", replace: true });
      for (const queryKey of teamKeys(team.slug)) queryClient.removeQueries({ queryKey });
      for (const { slug } of team.heaps) {
        const heap = { team: team.slug, heap: slug };
        for (const key of [
          ...heapRecordKeys(heap),
          rankedKey(heap),
          closedKey(heap),
          tagsKey(heap),
          parametersKey(heap),
        ]) {
          queryClient.removeQueries({ queryKey: key });
        }
      }
      await invalidateMe(queryClient);
      if (blockAdds) await queryClient.invalidateQueries({ queryKey: teamBlocksKey });
    },
  });
}

const teamBlocksKey = apiKey("/api/v1/me/team-blocks");

/** The teams the signed-in user left and blocked from adding them again, newest first. Only Account asks. */
export function useTeamBlocks() {
  return useQuery({
    queryKey: teamBlocksKey,
    queryFn: async () => unwrap(await api.GET("/api/v1/me/team-blocks")).blocks,
    staleTime: 30_000,
  });
}

/** Lifts a block, so the team's admins can add the user again. Lifting one that's gone already succeeds. */
export function useLiftTeamBlock() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (block: TeamAddBlock) =>
      ensureOk(await api.DELETE("/api/v1/me/team-blocks/{team}", { params: { path: { team: block.team.id } } })),
    onSuccess: (_, block) =>
      queryClient.setQueryData<TeamAddBlock[]>(teamBlocksKey, (list) =>
        list?.filter((other) => other.team.id !== block.team.id),
      ),
    onSettled: () => queryClient.invalidateQueries({ queryKey: teamBlocksKey }),
  });
}

const usersKey = (query: string) => apiKey("/api/v1/users", { query: { query } });

/**
 * Whether the server takes `query` as a user lookup: 3 characters, or a whole username shorter than that (`ab`), which
 * then matches only that username.
 */
export function isUserQuery(query: string): boolean {
  const text = query.trim().toLowerCase();
  return [...text].length >= 3 || /^[a-z][a-z0-9]$/.test(text);
}

/**
 * Users with a word of their name starting with `query`, or whose email is `query` in full. Runs once `query` has
 * the 3 characters the server needs.
 */
export function useFindUsers(query: string) {
  const text = query.trim();
  return useQuery({
    queryKey: usersKey(text),
    queryFn: async () => unwrap(await api.GET("/api/v1/users", { params: { query: { query: text } } })),
    enabled: isUserQuery(text),
    placeholderData: keepPreviousData,
    staleTime: 30_000,
  });
}

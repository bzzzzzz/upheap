import type { HeapRef } from "../api/client";
import type { Me } from "../api/schema";
import { useMe } from "../api/queries/me";

type NamedTeam = { name: string; personal: boolean };

/**
 * How the web app names a team. Display only: the stored name is unchanged. A personal team shows as "<display
 * name>'s team" (ux.md, Teams and Team), as its stored name is its owner's and reads as a person.
 */
export function teamName(team: NamedTeam, me: Me): string {
  return team.personal ? `${me.user.display_name}'s team` : team.name;
}

/** `teamName` for a component that doesn't hold `me`; until it loads, the stored name. */
export function useTeamName(team: NamedTeam): string {
  const { data: me } = useMe();
  return me ? teamName(team, me) : team.name;
}

/**
 * The team a heap's title names after its own name ("Launch · Acme"): a shared team's label, or `undefined` for a
 * personal heap, which needs no team, or a team the user isn't in.
 */
export function titleTeam(me: Me | undefined, heapRef: HeapRef | undefined): string | undefined {
  const team = me?.teams.find((t) => t.slug === heapRef?.team);
  return me && team && !team.personal ? teamName(team, me) : undefined;
}

/** The name of a heap, from the caller's teams; its slug until `me` holds it. */
export function heapNameOf(me: Me | undefined, heap: HeapRef): string {
  return me?.teams.find((team) => team.slug === heap.team)?.heaps.find((h) => h.slug === heap.heap)?.name ?? heap.heap;
}

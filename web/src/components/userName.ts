import type { UserRef } from "../api/schema";
import { useMe } from "../api/queries/me";

/**
 * How a user is named after "by": "you" for the viewer, as History says "You", or their display name. `undefined` when
 * there's no user to name.
 */
export function useUserName(user: UserRef | null | undefined): string | undefined {
  const { data: me } = useMe();
  if (!user) return undefined;
  return user.id === me?.user.id ? "you" : user.display_name;
}

/** The same name where it starts a sentence: "You" for the viewer, the display name as its owner wrote it. */
export function useUserNameAtStart(user: UserRef | null | undefined): string | undefined {
  const name = useUserName(user);
  return name === "you" ? "You" : name;
}

/** The first letters of the first and last word of a name, in capitals: "Ben Kowalski" is "BK". */
export function initials(name: string): string {
  const words = name.trim().split(/\s+/);
  return [words[0], words.length > 1 ? words.at(-1) : undefined]
    .map((word) => Array.from(word ?? "")[0] ?? "")
    .join("")
    .toUpperCase();
}

const AVATAR_CLASSES = [
  "bg-avatar-1 text-avatar-1-ink",
  "bg-avatar-2 text-avatar-2-ink",
  "bg-avatar-3 text-avatar-3-ink",
  "bg-avatar-4 text-avatar-4-ink",
  "bg-avatar-5 text-avatar-5-ink",
];

/** The colour classes of a user's avatar, picked by their id so it stays the same. */
export function avatarClass(id: string): string {
  return AVATAR_CLASSES[[...id].reduce((sum, char) => sum + char.charCodeAt(0), 0) % AVATAR_CLASSES.length] ?? "";
}

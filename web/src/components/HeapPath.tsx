import { Link, useNavigate } from "@tanstack/react-router";
import { Button, Menu, MenuTrigger } from "react-aria-components";

import type { HeapRef } from "../api/client";
import type { Me } from "../api/schema";
import { PHONE, useMedia } from "./media";
import { MenuEntry, MenuPopover } from "./Menu";

type Heap = Me["teams"][number]["heaps"][number];

/** The path folds its middle past this many parents: a phone's line holds fewer names than a wide screen's. */
const MOST_ON_PHONE = 2;
const MOST_ON_WIDE = 4;

const archivedMark = <span className="rounded-md bg-sunken px-2 py-0.5 text-xs text-ink-soft">Archived</span>;

const linkClass =
  "rounded-sm outline-none hover:text-ink focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent";

/**
 * The parents of the heap on screen above its page, top first (ux.md, Layout). The team's root heap, or one `me` doesn't
 * list yet, has none and renders nothing, so its page doesn't move.
 */
export function HeapPath({ me, heapRef }: { me: Me; heapRef: HeapRef }) {
  const phone = useMedia(PHONE);
  const navigate = useNavigate();
  const team = me.teams.find((t) => t.slug === heapRef.team);
  const parents: Heap[] = [];
  let parentId = team?.heaps.find((heap) => heap.slug === heapRef.heap)?.parent_id;
  while (team && parentId) {
    const parent = team.heaps.find((heap) => heap.id === parentId);
    if (!parent) break;
    parents.unshift(parent);
    parentId = parent.parent_id;
  }
  if (!team || parents.length === 0) return null;

  // A fold keeps the top heap and the direct parent, and hides the ones between.
  const folds = parents.length > (phone ? MOST_ON_PHONE : MOST_ON_WIDE);
  const folded = folds ? parents.slice(1, -1) : [];
  const open = (heap: Heap) => ({
    to: "/teams/$team/heaps/$heap" as const,
    params: { team: team.slug, heap: heap.slug },
  });

  const heapLink = (heap: Heap) => (
    <li key={heap.id} className="flex items-center gap-1.5">
      <Link {...open(heap)} className={linkClass}>
        {heap.name}
      </Link>
      {heap.archived && archivedMark}
      <span aria-hidden="true">›</span>
    </li>
  );

  return (
    // Pulled close to the page's heading, which then overlaps its box: stacked above it, so its links stay clickable.
    <nav aria-label="Parent heaps" className="relative z-[1] mt-3 text-[13px] text-muted sm:-mb-4">
      <ol className="flex flex-wrap items-center gap-x-1.5 gap-y-0.5">
        {heapLink(parents[0] as Heap)}
        {folds && (
          <li className="flex items-center gap-1.5">
            <MenuTrigger>
              <Button aria-label="More parent heaps" className={`${linkClass} px-1`}>
                …
              </Button>
              <MenuPopover placement="bottom start">
                <Menu aria-label="More parent heaps" className="outline-none">
                  {folded.map((heap) => (
                    <MenuEntry key={heap.id} id={heap.id} onAction={() => void navigate(open(heap))}>
                      {heap.name}
                      {heap.archived && archivedMark}
                    </MenuEntry>
                  ))}
                </Menu>
              </MenuPopover>
            </MenuTrigger>
            <span aria-hidden="true">›</span>
          </li>
        )}
        {parents.slice(folds ? -1 : 1).map(heapLink)}
      </ol>
    </nav>
  );
}
